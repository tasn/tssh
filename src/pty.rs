//! Running ssh on a pty we own, so it sends window-change messages and we can
//! resize it, and so password prompts work for foreground attempts.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use tokio::io::unix::AsyncFd;
use tokio::sync::{mpsc, oneshot};

pub enum PtyEvent {
    Output(Vec<u8>),
    /// Child exited: its exit code, or 255 if killed by a signal.
    Exit(i32),
}

pub struct PtyChild {
    pub master: Arc<AsyncFd<OwnedFd>>,
    pub writer: mpsc::UnboundedSender<Vec<u8>>,
    kill: Option<oneshot::Sender<()>>,
}

impl PtyChild {
    pub fn write(&self, b: &[u8]) {
        let _ = self.writer.send(b.to_vec());
    }

    pub fn resize(&self, ws: &libc::winsize) {
        unsafe {
            libc::ioctl(self.master.get_ref().as_raw_fd(), libc::TIOCSWINSZ, ws);
        }
    }

    /// Kill ssh and its process group. The Exit event still follows.
    pub fn kill(&mut self) {
        if let Some(k) = self.kill.take() {
            let _ = k.send(());
        }
    }
}

impl Drop for PtyChild {
    fn drop(&mut self) {
        self.kill();
    }
}

fn set_flags(fd: i32, cloexec: bool, nonblock: bool) {
    unsafe {
        if cloexec {
            let f = libc::fcntl(fd, libc::F_GETFD);
            libc::fcntl(fd, libc::F_SETFD, f | libc::FD_CLOEXEC);
        }
        if nonblock {
            let f = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, f | libc::O_NONBLOCK);
        }
    }
}

/// Spawn `prog args` on a new pty. Events are sent as `(tag, PtyEvent)`.
pub fn spawn<T: Copy + Send + 'static>(
    prog: &str,
    args: &[String],
    ws: &libc::winsize,
    tag: T,
    events: mpsc::UnboundedSender<(T, PtyEvent)>,
) -> io::Result<PtyChild> {
    let (master, slave) = unsafe {
        let mut m: libc::c_int = -1;
        let mut s: libc::c_int = -1;
        // A mutable copy: macOS declares the winsize argument *mut, Linux *const.
        let mut ws = *ws;
        if libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null_mut(), &raw mut ws) != 0 {
            return Err(io::Error::last_os_error());
        }
        (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s))
    };
    set_flags(master.as_raw_fd(), true, true);
    set_flags(slave.as_raw_fd(), true, false);

    let mut cmd = tokio::process::Command::new(prog);
    cmd.args(args)
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave);
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    drop(cmd); // closes our copies of the slave

    // SAFETY: OwnedFd keeps the descriptor open and unchanged for the AsyncFd's lifetime.
    let master = Arc::new(unsafe { AsyncFd::register(master) }.map_err(io::Error::from)?);

    // Reader. Signals `rdone` at EOF so the exit event is sent after all output.
    let (rdone_tx, rdone) = oneshot::channel::<()>();
    {
        let master = master.clone();
        let events = events.clone();
        tokio::spawn(async move {
            let _rdone = rdone_tx;
            let mut buf = vec![0u8; 16384];
            loop {
                let Ok(mut guard) = master.readable().await else { break };
                match guard.try_io(|fd| {
                    let n = unsafe { libc::read(fd.get_ref().as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                    if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
                }) {
                    Ok(Ok(0)) => break,
                    Ok(Ok(n)) => {
                        if events.send((tag, PtyEvent::Output(buf[..n].to_vec()))).is_err() {
                            break;
                        }
                    }
                    Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                    Ok(Err(_)) => break, // EIO: slave side closed
                    Err(_would_block) => {}
                }
            }
        });
    }

    // Writer.
    let (wtx, mut wrx) = mpsc::unbounded_channel::<Vec<u8>>();
    {
        let master = master.clone();
        tokio::spawn(async move {
            while let Some(data) = wrx.recv().await {
                let mut off = 0;
                while off < data.len() {
                    let Ok(mut guard) = master.writable().await else { return };
                    match guard.try_io(|fd| {
                        let n = unsafe {
                            libc::write(fd.get_ref().as_raw_fd(), data[off..].as_ptr().cast(), data.len() - off)
                        };
                        if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
                    }) {
                        Ok(Ok(n)) => off += n,
                        Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                        Ok(Err(_)) => return,
                        Err(_would_block) => {}
                    }
                }
            }
        });
    }

    // Waiter / killer.
    let (ktx, krx) = oneshot::channel::<()>();
    let pid = child.id();
    tokio::spawn(async move {
        let status = tokio::select! {
            s = child.wait() => s,
            _ = krx => {
                if let Some(pid) = pid {
                    // Not yet reaped, so the pid is still ours: kill the whole group.
                    unsafe { libc::kill(-(pid as i32), libc::SIGKILL); }
                }
                let _ = child.start_kill();
                child.wait().await
            }
        };
        // Let the reader drain what the child wrote before it exited (bounded: a
        // grandchild may keep the pty open).
        let _ = tokio::time::timeout(std::time::Duration::from_millis(300), rdone).await;
        let code = match status {
            Ok(s) => s.code().unwrap_or(255),
            Err(_) => 255,
        };
        let _ = events.send((tag, PtyEvent::Exit(code)));
    });

    Ok(PtyChild { master, writer: wtx, kill: Some(ktx) })
}
