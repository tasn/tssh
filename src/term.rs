//! Local terminal handling: raw mode, restore on every exit path, window size.

use std::io::{self, Write};
use std::sync::Mutex;

static SAVED: Mutex<Option<libc::termios>> = Mutex::new(None);

/// Sequences that undo modes a remote program may have left enabled: mouse
/// reporting, bracketed paste, focus events, application cursor/keypad, scroll
/// region, hidden cursor, attributes. Used on disconnect, before a new attach,
/// and on exit.
pub const RESET_MODES: &str = "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l\
\x1b[?2004l\x1b[?1004l\x1b[?1l\x1b>\x1b7\x1b[r\x1b8\x1b[?25h\x1b[0m";
/// Leave the alternate screen (only on abnormal exit; the multiplexer does it otherwise).
pub const LEAVE_ALT: &str = "\x1b[?1049l";

pub fn is_tty(fd: i32) -> bool {
    unsafe { libc::isatty(fd) == 1 }
}

pub fn enter_raw() -> io::Result<()> {
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut t) != 0 {
            return Err(io::Error::last_os_error());
        }
        {
            let mut saved = SAVED.lock().unwrap();
            if saved.is_none() {
                *saved = Some(t);
            }
        }
        let mut raw = t;
        libc::cfmakeraw(&mut raw);
        if libc::tcsetattr(0, libc::TCSADRAIN, &raw) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Restore the saved terminal attributes. Safe to call repeatedly and from a panic hook.
pub fn restore() {
    let saved = match SAVED.try_lock() {
        Ok(g) => *g,
        Err(_) => return,
    };
    if let Some(t) = saved {
        unsafe {
            libc::tcsetattr(0, libc::TCSADRAIN, &t);
        }
    }
}

pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write_out(RESET_MODES.as_bytes());
        write_out(LEAVE_ALT.as_bytes());
        restore();
        prev(info);
    }));
}

pub fn winsize() -> libc::winsize {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(0, libc::TIOCGWINSZ, &mut ws) != 0 || ws.ws_row == 0 {
            ws.ws_row = 24;
            ws.ws_col = 80;
        }
        ws
    }
}

pub fn write_out(b: &[u8]) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(b);
    let _ = out.flush();
}
