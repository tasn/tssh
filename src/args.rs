//! Command-line parsing. tssh accepts ssh's own options (passed through to every
//! ssh it runs) plus its own: -s/--session, -b/--backend, --resume.
//! Note: -s and -b are taken by tssh, so ssh's -s (subsystem) and -b (bind address)
//! are unavailable (use -o BindAddress=... for the latter).

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Tmux,
    Screen,
    Zellij,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::Tmux => "tmux",
            Backend::Screen => "screen",
            Backend::Zellij => "zellij",
        }
    }
}

#[derive(Debug)]
pub struct Args {
    pub ssh_opts: Vec<String>,
    pub host: String,
    /// Named session to share (`tssh-NAME`); None: a new session per invocation (`tssh-<ID>`).
    pub session: Option<String>,
    pub backend: Backend,
    /// Given with -b/--backend (otherwise the config file may choose).
    pub backend_set: bool,
    pub resume: Option<String>,
    /// `--resume` without an ID: choose from the server's sessions.
    pub pick: bool,
    /// `--list`: print the server's tssh sessions instead of connecting.
    pub list: bool,
}

pub enum Parsed {
    Run(Args),
    Help,
    Version,
    Completions(Shell),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Zsh,
    Bash,
}

#[derive(Debug)]
pub struct ArgError(pub String);

impl fmt::Display for ArgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub const USAGE: &str = "\
usage: tssh [ssh options] [-s session] [-b tmux|screen|zellij] [--resume [ID]] host
       tssh [ssh options] [-b tmux|screen|zellij] --list host

Persistent SSH sessions backed by tmux, screen or zellij, reconnecting
instantly after network changes, drops and sleep.

  -s, --session NAME   attach to (or create) the shared session tssh-NAME [A-Za-z0-9_-]
                       default: a new session per invocation, tssh-<ID>
  -b, --backend NAME   tmux (default), screen or zellij; default settable in
                       ~/.config/tssh/config.toml (top level or [host.NAME])
      --resume [ID]    reconnect as an earlier invocation (its tssh-<ID> session);
                       without ID, choose from the server's tssh sessions
      --list           list the server's tssh sessions and how to rejoin them
  -h, --help           show this help
  -V, --version        show version
      --completions SHELL  print a completion script (zsh or bash), e.g. in ~/.zshrc:
                           source <(tssh --completions zsh)

All other options are passed to ssh (e.g. -A, -J, -p, -i, -o, -F, -l).
Port forwarding (-L/-R/-D/-W) and -N/-f/-O/-M are not supported.
Send SIGUSR1 to force a reconnect.";

/// ssh options that take an argument (from ssh's getopt string), minus b and s.
const SSH_WITH_ARG: &str = "BcDEeFIiJLlmOoPpQRSWw";
/// ssh options without argument that we pass through.
const SSH_FLAGS: &str = "146afgknqtvxACGKMNTXYy";
/// Options we refuse: they don't make sense with a reconnecting proxy.
const REJECTED: &str = "LRDWNfOM";

fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn valid_id(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn parse_backend(s: &str) -> Result<Backend, ArgError> {
    match s {
        "tmux" => Ok(Backend::Tmux),
        "screen" => Ok(Backend::Screen),
        "zellij" => Ok(Backend::Zellij),
        _ => Err(ArgError(format!("unknown backend '{s}' (tmux, screen or zellij)"))),
    }
}

pub fn parse<I: IntoIterator<Item = String>>(argv: I) -> Result<Parsed, ArgError> {
    let mut it = argv.into_iter().peekable();
    let mut ssh_opts = Vec::new();
    let mut host: Option<String> = None;
    let mut session: Option<String> = None;
    let mut backend: Option<Backend> = None;
    let mut resume = None;
    let mut list = false;
    let mut pick = false;

    let need = |it: &mut dyn Iterator<Item = String>, what: &str| {
        it.next().ok_or_else(|| ArgError(format!("option {what} needs an argument")))
    };

    while let Some(a) = it.next() {
        if let Some(long) = a.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (long, None),
            };
            match name {
                "" => {
                    // "--": the next argument is the host.
                    if host.is_none() {
                        host = it.next();
                    }
                    if let Some(extra) = it.next() {
                        return Err(ArgError(format!("unexpected argument '{extra}' (tssh does not run remote commands)")));
                    }
                    break;
                }
                "help" => return Ok(Parsed::Help),
                "version" => return Ok(Parsed::Version),
                "list" => list = true,
                "resume" if inline.is_none() => {
                    // The ID is optional: without one, pick interactively.
                    if it.peek().is_some_and(|v| valid_id(v)) {
                        resume = it.next();
                    } else {
                        pick = true;
                    }
                }
                "completions" => {
                    let v = match inline {
                        Some(v) => v,
                        None => need(&mut it, &a)?,
                    };
                    return match v.as_str() {
                        "zsh" => Ok(Parsed::Completions(Shell::Zsh)),
                        "bash" => Ok(Parsed::Completions(Shell::Bash)),
                        _ => Err(ArgError(format!("unknown shell '{v}' for --completions (zsh or bash)"))),
                    };
                }
                "session" | "backend" | "resume" => {
                    let v = match inline {
                        Some(v) => v,
                        None => need(&mut it, &a)?,
                    };
                    match name {
                        "session" => session = Some(v),
                        "backend" => backend = Some(parse_backend(&v)?),
                        _ => resume = Some(v),
                    }
                }
                _ => return Err(ArgError(format!("unknown option --{name}"))),
            }
            continue;
        }
        if a.len() > 1 && a.starts_with('-') {
            let chars: Vec<char> = a[1..].chars().collect();
            let mut i = 0;
            while i < chars.len() {
                let c = chars[i];
                let rest: String = chars[i + 1..].iter().collect();
                let takes_arg = c == 's' || c == 'b' || SSH_WITH_ARG.contains(c);
                if c == 'h' {
                    return Ok(Parsed::Help);
                }
                if c == 'V' {
                    return Ok(Parsed::Version);
                }
                if REJECTED.contains(c) {
                    return Err(ArgError(format!("ssh option -{c} is not supported by tssh")));
                }
                if takes_arg {
                    let v = if !rest.is_empty() { rest } else { need(&mut it, &format!("-{c}"))? };
                    match c {
                        's' => session = Some(v),
                        'b' => backend = Some(parse_backend(&v)?),
                        _ => {
                            ssh_opts.push(format!("-{c}"));
                            ssh_opts.push(v);
                        }
                    }
                    break;
                }
                if c == 't' || c == 'T' {
                    // tssh always uses -tt.
                } else if SSH_FLAGS.contains(c) {
                    ssh_opts.push(format!("-{c}"));
                } else {
                    return Err(ArgError(format!("unknown option -{c}")));
                }
                i += 1;
            }
            continue;
        }
        if host.is_none() {
            host = Some(a);
        } else {
            return Err(ArgError(format!("unexpected argument '{a}' (tssh does not run remote commands)")));
        }
    }

    let host = host.ok_or_else(|| ArgError("missing host".into()))?;
    if let Some(session) = &session
        && !valid_name(session) {
            return Err(ArgError(format!("invalid session name '{session}' (allowed: A-Z a-z 0-9 _ -)")));
        }
    if let Some(r) = &resume
        && !valid_id(r) {
            return Err(ArgError(format!("invalid --resume ID '{r}' (16 hex digits)")));
        }
    if list && (session.is_some() || resume.is_some() || pick) {
        return Err(ArgError("--list can't be combined with --session or --resume".into()));
    }
    if session.is_some() && (resume.is_some() || pick) {
        return Err(ArgError("--session can't be combined with --resume".into()));
    }
    Ok(Parsed::Run(Args {
        ssh_opts,
        host,
        session,
        backend: backend.unwrap_or(Backend::Tmux),
        backend_set: backend.is_some(),
        resume,
        pick,
        list,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(v: &[&str]) -> Args {
        match parse(v.iter().map(|s| s.to_string())).unwrap() {
            Parsed::Run(a) => a,
            _ => panic!("expected run"),
        }
    }

    #[test]
    fn basic() {
        let a = run(&["-A", "-p", "2222", "host", "-s", "work", "--backend=screen"]);
        assert_eq!(a.ssh_opts, vec!["-A", "-p", "2222"]);
        assert_eq!(a.host, "host");
        assert_eq!(a.session.as_deref(), Some("work"));
        assert_eq!(a.backend, Backend::Screen);
    }

    #[test]
    fn clusters() {
        let a = run(&["-Ap22", "-oFoo=bar", "-tt", "u@h", "--session", "x_1"]);
        assert_eq!(a.ssh_opts, vec!["-A", "-p", "22", "-o", "Foo=bar"]);
        assert_eq!(a.host, "u@h");
        assert_eq!(a.session.as_deref(), Some("x_1"));
    }

    #[test]
    fn completions() {
        let p = parse(["--completions", "zsh"].iter().map(|s| s.to_string())).unwrap();
        assert!(matches!(p, Parsed::Completions(Shell::Zsh)));
        let p = parse(["--completions=bash"].iter().map(|s| s.to_string())).unwrap();
        assert!(matches!(p, Parsed::Completions(Shell::Bash)));
        assert!(parse(["--completions", "fish"].iter().map(|s| s.to_string())).is_err());
    }

    #[test]
    fn list() {
        let a = run(&["-A", "--list", "h"]);
        assert!(a.list);
        assert_eq!(a.ssh_opts, vec!["-A"]);
        assert!(parse(["--list", "-s", "x", "h"].iter().map(|s| s.to_string())).is_err());
    }

    #[test]
    fn resume() {
        let a = run(&["--resume", "0123456789abcdef", "h"]);
        assert_eq!(a.resume.as_deref(), Some("0123456789abcdef"));
        assert!(!a.pick);
        let a = run(&["--resume", "h"]);
        assert!(a.pick && a.resume.is_none());
        assert_eq!(a.host, "h");
        let a = run(&["h", "--resume"]);
        assert!(a.pick);
        assert!(parse(["--resume", "-s", "x", "h"].iter().map(|s| s.to_string())).is_err());
    }

    #[test]
    fn errors() {
        let e = |v: &[&str]| parse(v.iter().map(|s| s.to_string())).is_err();
        assert!(e(&["-L", "1:a:2", "h"]));
        assert!(e(&["h", "ls"]));
        assert!(e(&["h", "-s", "bad name"]));
        assert!(e(&["h", "--resume", "xyz"]));
        assert!(e(&[]));
    }
}
