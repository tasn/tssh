//! Suspicion sources that aren't signals: network changes and wake from sleep.

use std::time::Duration;

/// Detects suspend/resume by comparing a clock that pauses during sleep with one that doesn't.
pub struct WakeDetector {
    last: (Duration, Duration),
}

fn clock(id: libc::clockid_t) -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(id, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

#[cfg(target_os = "linux")]
fn clocks() -> (Duration, Duration) {
    (clock(libc::CLOCK_MONOTONIC), clock(libc::CLOCK_BOOTTIME))
}

#[cfg(target_os = "macos")]
fn clocks() -> (Duration, Duration) {
    // UPTIME_RAW pauses during sleep (mach_absolute_time); MONOTONIC_RAW doesn't (mach_continuous_time).
    (clock(libc::CLOCK_UPTIME_RAW), clock(libc::CLOCK_MONOTONIC_RAW))
}

impl WakeDetector {
    pub fn new() -> Self {
        WakeDetector { last: clocks() }
    }

    /// Returns true if the machine slept for more than 2s since the last call.
    pub fn check(&mut self) -> bool {
        let now = clocks();
        let paused = now.0.saturating_sub(self.last.0);
        let total = now.1.saturating_sub(self.last.1);
        self.last = now;
        total.saturating_sub(paused) > Duration::from_secs(2)
    }
}

/// Start watching for network changes; calls `on_change` from a background thread.
#[cfg(target_os = "linux")]
pub fn watch_network<F: Fn() + Send + 'static>(on_change: F) {
    std::thread::spawn(move || {
        if let Err(e) = netlink::run(on_change) {
            crate::log(&format!("netlink watcher stopped: {e}"));
        }
    });
}

#[cfg(target_os = "macos")]
pub fn watch_network<F: Fn() + Send + 'static>(_on_change: F) {
    // TODO: SystemConfiguration (SCDynamicStore State:/Network/Global/IPv4|IPv6) or
    // NWPathMonitor. Until then macOS relies on wake detection, unanswered input and
    // ServerAlive.
}

#[cfg(target_os = "linux")]
mod netlink {
    //! Raw NETLINK_ROUTE socket. We keep the set of addresses and default routes and
    //! report only real changes: IPv6 router advertisements re-announce existing
    //! addresses/routes constantly and must not trigger reconnects.

    use std::collections::HashSet;
    use std::io;

    const RTMGRP_IPV4_IFADDR: u32 = 0x10;
    const RTMGRP_IPV4_ROUTE: u32 = 0x40;
    const RTMGRP_IPV6_IFADDR: u32 = 0x100;
    const RTMGRP_IPV6_ROUTE: u32 = 0x400;
    const NLMSG_DONE: u16 = 3;
    const RTM_NEWADDR: u16 = 20;
    const RTM_DELADDR: u16 = 21;
    const RTM_GETADDR: u16 = 22;
    const RTM_NEWROUTE: u16 = 24;
    const RTM_DELROUTE: u16 = 25;
    const RTM_GETROUTE: u16 = 26;
    const NLM_F_REQUEST: u16 = 1;
    const NLM_F_DUMP: u16 = 0x300;
    const RT_SCOPE_HOST: u8 = 254;
    const RT_TABLE_MAIN: u32 = 254;

    #[derive(Hash, PartialEq, Eq)]
    enum Key {
        Addr(u8, u32, Vec<u8>),
        Route(u8, u32, Vec<u8>),
    }

    fn attrs(mut b: &[u8]) -> Vec<(u16, &[u8])> {
        let mut v = Vec::new();
        while b.len() >= 4 {
            let len = u16::from_ne_bytes([b[0], b[1]]) as usize;
            let ty = u16::from_ne_bytes([b[2], b[3]]);
            if len < 4 || len > b.len() {
                break;
            }
            v.push((ty, &b[4..len]));
            let adv = (len + 3) & !3;
            if adv >= b.len() {
                break;
            }
            b = &b[adv..];
        }
        v
    }

    fn key_of(ty: u16, body: &[u8]) -> Option<Key> {
        match ty {
            RTM_NEWADDR | RTM_DELADDR if body.len() >= 8 => {
                let family = body[0];
                let scope = body[3];
                let index = u32::from_ne_bytes(body[4..8].try_into().unwrap());
                if scope == RT_SCOPE_HOST {
                    return None;
                }
                let at = attrs(&body[8..]);
                // IFA_LOCAL (2) if present, else IFA_ADDRESS (1).
                let addr = at.iter().find(|a| a.0 == 2).or_else(|| at.iter().find(|a| a.0 == 1))?;
                Some(Key::Addr(family, index, addr.1.to_vec()))
            }
            RTM_NEWROUTE | RTM_DELROUTE if body.len() >= 12 => {
                let family = body[0];
                let dst_len = body[1];
                if dst_len != 0 {
                    return None; // only default routes matter
                }
                let at = attrs(&body[12..]);
                let mut table = body[4] as u32;
                let mut oif = 0u32;
                let mut gw = Vec::new();
                for (t, v) in at {
                    match t {
                        15 if v.len() >= 4 => table = u32::from_ne_bytes(v[..4].try_into().unwrap()),
                        4 if v.len() >= 4 => oif = u32::from_ne_bytes(v[..4].try_into().unwrap()),
                        5 => gw = v.to_vec(),
                        _ => {}
                    }
                }
                if table != RT_TABLE_MAIN {
                    return None;
                }
                Some(Key::Route(family, oif, gw))
            }
            _ => None,
        }
    }

    fn send_dump(fd: i32, ty: u16, seq: u32) -> io::Result<()> {
        let mut msg = [0u8; 16 + 12];
        let len = if ty == RTM_GETADDR { 16 + 8 } else { 16 + 12 };
        msg[0..4].copy_from_slice(&(len as u32).to_ne_bytes());
        msg[4..6].copy_from_slice(&ty.to_ne_bytes());
        msg[6..8].copy_from_slice(&(NLM_F_REQUEST | NLM_F_DUMP).to_ne_bytes());
        msg[8..12].copy_from_slice(&seq.to_ne_bytes());
        // family AF_UNSPEC (0) in the body.
        let n = unsafe { libc::send(fd, msg.as_ptr().cast(), len, 0) };
        if n < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    pub fn run<F: Fn()>(on_change: F) -> io::Result<()> {
        let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_ROUTE) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut sa: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        sa.nl_family = libc::AF_NETLINK as u16;
        sa.nl_groups = RTMGRP_IPV4_IFADDR | RTMGRP_IPV6_IFADDR | RTMGRP_IPV4_ROUTE | RTMGRP_IPV6_ROUTE;
        if unsafe { libc::bind(fd, (&sa as *const libc::sockaddr_nl).cast(), std::mem::size_of_val(&sa) as u32) } < 0 {
            return Err(io::Error::last_os_error());
        }

        let mut state: HashSet<Key> = HashSet::new();
        // Initial dumps: addresses, then routes. Changes are reported only after both.
        let mut pending_dumps = vec![RTM_GETROUTE, RTM_GETADDR];
        let mut ready = false;
        send_dump(fd, pending_dumps.pop().unwrap(), 1)?;

        let mut buf = vec![0u8; 65536];
        loop {
            let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                if e.raw_os_error() == Some(libc::ENOBUFS) {
                    // Overflowed: we lost events, so assume something changed.
                    if ready {
                        on_change();
                    }
                    continue;
                }
                return Err(e);
            }
            let mut b = &buf[..n as usize];
            let mut changed = false;
            while b.len() >= 16 {
                let len = u32::from_ne_bytes(b[0..4].try_into().unwrap()) as usize;
                let ty = u16::from_ne_bytes(b[4..6].try_into().unwrap());
                if len < 16 || len > b.len() {
                    break;
                }
                let body = &b[16..len];
                if ty == NLMSG_DONE {
                    match pending_dumps.pop() {
                        Some(next) => send_dump(fd, next, 2)?,
                        None => ready = true,
                    }
                } else if let Some(k) = key_of(ty, body) {
                    let c = match ty {
                        RTM_NEWADDR | RTM_NEWROUTE => state.insert(k),
                        _ => state.remove(&k),
                    };
                    changed |= c;
                }
                let adv = (len + 3) & !3;
                if adv >= b.len() {
                    break;
                }
                b = &b[adv..];
            }
            if changed && ready {
                on_change();
            }
        }
    }
}
