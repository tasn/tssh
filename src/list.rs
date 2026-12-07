//! `tssh --list host`: show the server's tssh sessions and how to rejoin each.
//! Also the session table for `tssh -s host` (see app.rs).

use crate::args::{Args, Backend};
use crate::remote;
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub struct Session {
    pub name: String,
    windows: String,
    attached: Option<bool>,
    activity: Option<u64>,
}

fn quote(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./=:@,+%".contains(&b)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

fn ago(now: u64, t: Option<u64>) -> String {
    let Some(t) = t else { return "-".into() };
    let d = now.saturating_sub(t);
    match d {
        0..60 => "now".into(),
        60..3600 => format!("{}m ago", d / 60),
        3600..86400 => format!("{}h ago", d / 3600),
        _ => format!("{}d ago", d / 86400),
    }
}

/// The command that rejoins session `name`, with the same ssh options and backend
/// as this call: `-s X` for `tssh-X` (an invocation's ID or a name).
pub fn join_command(args: &Args, name: &str) -> String {
    let rest = name.strip_prefix("tssh-").unwrap_or(name);
    let mut v = vec!["tssh".to_string(), "-s".into(), rest.to_string()];
    if args.backend != Backend::Tmux {
        v.extend(["-b".into(), args.backend.name().into()]);
    }
    v.extend(args.ssh_opts.iter().map(|o| quote(o)));
    v.push(quote(&args.host));
    v.join(" ")
}

/// The session list between `TSSH-LIST <nonce>` and `TSSH-LIST-END <nonce>`,
/// most recently active first. The server's output is not trusted: names are
/// printed, sent back as a choice and put in rejoin commands, so anything but
/// `tssh-[A-Za-z0-9_-]+` is dropped (no escape sequences, no shell syntax).
pub fn parse(out: &str, nonce: &str) -> Option<(u64, Vec<Session>)> {
    let begin = format!("TSSH-LIST {nonce} ");
    let end = format!("TSSH-LIST-END {nonce}");
    let mut lines = out.lines().map(|l| l.trim_end_matches('\r'));
    let now = lines.by_ref().find_map(|l| l.strip_prefix(begin.as_str()))?.trim().parse().ok()?;
    let mut sessions = Vec::new();
    for l in lines {
        if l == end {
            sessions.sort_by_key(|s: &Session| std::cmp::Reverse(s.activity));
            return Some((now, sessions));
        }
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() != 4 || !f[0].strip_prefix("tssh-").is_some_and(crate::args::valid_name) {
            continue;
        }
        let windows = if !f[1].is_empty() && f[1].bytes().all(|b| b.is_ascii_digit()) { f[1] } else { "-" };
        sessions.push(Session {
            name: f[0].to_string(),
            windows: windows.to_string(),
            attached: f[2].parse::<u32>().ok().map(|n| n > 0),
            activity: f[3].parse().ok(),
        });
    }
    None
}

/// SESSION, ATTACHED, WINDOWS, ACTIVE.
pub fn cells(now: u64, s: &Session) -> Vec<String> {
    vec![
        s.name.clone(),
        match s.attached {
            Some(true) => "yes".into(),
            Some(false) => "no".into(),
            None => "-".into(),
        },
        s.windows.clone(),
        ago(now, s.activity),
    ]
}

/// Lines with every column but the last padded to its widest cell.
pub fn align(rows: &[Vec<String>]) -> Vec<String> {
    let mut width = Vec::new();
    for r in rows {
        width.resize(width.len().max(r.len()), 0);
        for (w, c) in width.iter_mut().zip(r) {
            *w = (*w).max(c.chars().count());
        }
    }
    rows.iter()
        .map(|r| {
            let mut l = String::new();
            for (i, c) in r.iter().enumerate() {
                if i + 1 < r.len() {
                    l.push_str(&format!("{c:<w$}  ", w = width[i]));
                } else {
                    l.push_str(c);
                }
            }
            l
        })
        .collect()
}

pub async fn run(args: &Args) -> i32 {
    let nonce = remote::rand_hex(8);
    let ssh = std::env::var("TSSH_SSH").unwrap_or_else(|_| "ssh".into());
    let remote_args = format!("list {} {nonce}", args.backend.name());
    let mut argv = vec!["-T".to_string()];
    argv.extend(remote::base_ssh_opts());
    argv.extend(args.ssh_opts.iter().cloned());
    argv.push(args.host.clone());
    argv.push(remote::command(&remote_args, &nonce, true));

    // ssh prompts on /dev/tty, so stdin can carry the helper in case it's not cached.
    let mut child = match tokio::process::Command::new(&ssh)
        .args(&argv)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("tssh: cannot run {ssh}: {e}");
            return 255;
        }
    };
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    tokio::spawn(async move {
        let _ = stdin.write_all(remote::upload_payload().as_bytes()).await;
    });
    let mut out = Vec::new();
    let _ = stdout.read_to_end(&mut out).await;
    let code = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(255);

    let Some((now, sessions)) = parse(&String::from_utf8_lossy(&out), &nonce) else {
        if code == 0 {
            eprintln!("tssh: no session list from {}", args.host);
            return 1;
        }
        return code;
    };
    if sessions.is_empty() {
        eprintln!("no tssh sessions on {}", args.host);
        return 0;
    }
    let mut rows = vec![["SESSION", "ATTACHED", "WINDOWS", "ACTIVE", "REJOIN"].map(String::from).to_vec()];
    for s in &sessions {
        let mut r = cells(now, s);
        r.push(join_command(args, &s.name));
        rows.push(r);
    }
    for l in align(&rows) {
        println!("{l}");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_between_markers() {
        let out = "motd junk\r\nTSSH-LIST n1 1000\r\ntssh-0a1b2c\t2\t0\t940\r\ntssh-work\t1\t1\t1000\r\nTSSH-LIST-END n1\r\n";
        let (now, s) = parse(out, "n1").unwrap();
        assert_eq!(now, 1000);
        assert_eq!(s.len(), 2);
        // Most recently active first.
        assert_eq!(s[0].name, "tssh-work");
        assert_eq!(s[0].attached, Some(true));
        assert_eq!(ago(now, s[1].activity), "1m ago");
        assert!(parse("TSSH-LIST n1 1000\n", "n1").is_none());
    }

    #[test]
    fn drops_untrusted_names() {
        let out = "TSSH-LIST n1 1000\ntssh-ok\t3\t0\t1\nwork\t1\t0\t1\ntssh-\t1\t0\t1\n\
                   tssh-a;rm -rf ~\t1\t0\t1\ntssh-\x1b]0;x\x07\t1\t0\t1\ntssh-w\t\x1b[2J\t0\t1\nTSSH-LIST-END n1\n";
        let (_, s) = parse(out, "n1").unwrap();
        let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["tssh-ok", "tssh-w"]);
        assert_eq!(s[1].windows, "-");
    }

    #[test]
    fn join_commands() {
        let args = crate::args::Args {
            ssh_opts: vec!["-A".into(), "-o".into(), "User=a b".into()],
            host: "box".into(),
            session: None,
            backend: Backend::Tmux,
            backend_set: false,
            pick: false,
            list: true,
        };
        assert_eq!(join_command(&args, "tssh-0a1b2c"), "tssh -s 0a1b2c -A -o 'User=a b' box");
        assert_eq!(join_command(&args, "tssh-work"), "tssh -s work -A -o 'User=a b' box");
    }
}
