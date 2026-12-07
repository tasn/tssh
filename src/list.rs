//! `tssh --list host`: show the server's tssh sessions and how to rejoin each.

use crate::args::{Args, Backend};
use crate::remote;
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Session {
    name: String,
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

/// The command that rejoins `s`, with the same ssh options and backend as this call.
fn join_command(args: &Args, s: &Session) -> String {
    let mut v = vec!["tssh".to_string()];
    match s.name.strip_prefix("tssh-").filter(|id| crate::args::valid_id(id)) {
        Some(id) => v.extend(["--resume".into(), id.to_string()]),
        None => v.extend(["-s".into(), s.name.clone()]),
    }
    if args.backend != Backend::Tmux {
        v.extend(["-b".into(), args.backend.name().into()]);
    }
    v.extend(args.ssh_opts.iter().map(|o| quote(o)));
    v.push(quote(&args.host));
    v.join(" ")
}

fn parse(out: &str, nonce: &str) -> Option<(u64, Vec<Session>)> {
    let begin = format!("TSSH-LIST {nonce} ");
    let end = format!("TSSH-LIST-END {nonce}");
    let mut lines = out.lines().map(|l| l.trim_end_matches('\r'));
    let now = lines.by_ref().find_map(|l| l.strip_prefix(begin.as_str()))?.trim().parse().ok()?;
    let mut sessions = Vec::new();
    for l in lines {
        if l == end {
            return Some((now, sessions));
        }
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() != 4 {
            continue;
        }
        sessions.push(Session {
            name: f[0].to_string(),
            windows: f[1].to_string(),
            attached: f[2].parse::<u32>().ok().map(|n| n > 0),
            activity: f[3].parse().ok(),
        });
    }
    None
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

    let Some((now, mut sessions)) = parse(&String::from_utf8_lossy(&out), &nonce) else {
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
    sessions.sort_by_key(|s| std::cmp::Reverse(s.activity));
    let rows: Vec<[String; 5]> = sessions
        .iter()
        .map(|s| {
            [
                s.name.clone(),
                s.windows.clone(),
                match s.attached {
                    Some(true) => "yes".into(),
                    Some(false) => "no".into(),
                    None => "-".into(),
                },
                ago(now, s.activity),
                join_command(args, s),
            ]
        })
        .collect();
    let header = ["SESSION", "WINDOWS", "ATTACHED", "ACTIVE", "REJOIN"];
    let mut width = header.map(str::len);
    for r in &rows {
        for (w, c) in width.iter_mut().zip(r.iter()) {
            *w = (*w).max(c.len());
        }
    }
    let line = |cells: [&str; 5]| {
        let mut l = String::new();
        for (i, c) in cells.iter().enumerate() {
            if i < 4 {
                l.push_str(&format!("{c:<w$}  ", w = width[i]));
            } else {
                l.push_str(c);
            }
        }
        println!("{l}");
    };
    line(header);
    for r in &rows {
        line([&r[0], &r[1], &r[2], &r[3], &r[4]]);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_between_markers() {
        let out = "motd junk\r\nTSSH-LIST n1 1000\r\ntssh-0123456789abcdef\t2\t0\t940\r\nwork\t1\t1\t1000\r\nTSSH-LIST-END n1\r\n";
        let (now, s) = parse(out, "n1").unwrap();
        assert_eq!(now, 1000);
        assert_eq!(s.len(), 2);
        assert_eq!(ago(now, s[0].activity), "1m ago");
        assert_eq!(s[1].attached, Some(true));
        assert!(parse("TSSH-LIST n1 1000\n", "n1").is_none());
    }

    #[test]
    fn join_commands() {
        let args = crate::args::Args {
            ssh_opts: vec!["-A".into(), "-o".into(), "User=a b".into()],
            host: "box".into(),
            session: None,
            backend: Backend::Tmux,
            resume: None,
            list: true,
        };
        let s = |n: &str| Session { name: n.into(), windows: "1".into(), attached: None, activity: None };
        assert_eq!(join_command(&args, &s("tssh-0123456789abcdef")), "tssh --resume 0123456789abcdef -A -o 'User=a b' box");
        assert_eq!(join_command(&args, &s("work")), "tssh -s work -A -o 'User=a b' box");
    }
}
