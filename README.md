# tssh

ssh into a tmux session that survives network changes, dropped connections
and laptop sleep.

    tssh myhost

tssh runs your normal `ssh`, so `~/.ssh/config`, ProxyJump, keys, the agent
and known_hosts work as usual. The server needs `sh` and tmux (or screen, or
zellij). Nothing is installed: no daemon, no open ports, no root.

## How it works

When ssh exits because the connection died, tssh opens a new one and
reattaches to the same session. tssh doesn't guess: a quiet connection is
left alone until ssh's keepalive gives up on it, after 6 to 8 seconds (2s
interval, 3 misses; set your own with `-o ServerAliveInterval=N -o
ServerAliveCountMax=N`).

If you can tell it's dead sooner, end it yourself: press the return (enter)
key, then `~`, then `.`. That's `<return>~.`, ssh's own disconnect sequence;
ssh exits and tssh reconnects right away. Inside a nested ssh, use
`<return>~~.` to reach the inner one. `kill -USR1` on tssh also forces a
reconnect.

While there is no connection, a status line shows on the bottom row and
tssh keeps retrying. Ctrl-C quits. Whenever tssh exits (you detach, it
gives up, or the login fails, e.g. a security key that isn't there after
wake), the session stays on the server and tssh prints how to get back:

    tssh: authentication failed
    To rejoin run: tssh -s 0e28e1 -A host

Both ends are plain ssh: tssh runs your `ssh` client, and on the server it
is your normal sshd and login shell. Each connection is `ssh -tt host
<command>`. The work on the server is done by a small POSIX sh script,
kept in `~/.cache/tssh/helper-<hash>.sh`. On first connect the command is
a short snippet that checks for the script and, if it's missing or its
checksum is wrong, reads it over the same connection and checks it again.
Reconnects just run `sh ~/.cache/tssh/helper-<hash>.sh`.
The script re-runs itself in your login shell (`$SHELL -l -i`, so your
profile and rc files load as with plain ssh), makes sure the session
exists, waits for tssh's go-ahead, and then `exec`s `tmux attach`.

## Sessions

    tssh host            new session per invocation, named tssh-<id>
    tssh -s work host    join tssh-work, creating it if needed
    tssh -s 0e28e1 host  rejoin an earlier invocation's session
    tssh -s host         choose one of the host's tssh sessions

tssh never kills sessions. Detach (`C-b d`) and the session stays on the
server, as with plain tmux. To see what's there before connecting:

    $ tssh --list host
    SESSION      ATTACHED  WINDOWS  ACTIVE  REJOIN
    tssh-77c1a0  yes       1        now     tssh -s 77c1a0 host
    tssh-work    no        2        5m ago  tssh -s work host
    tssh-0e28e1  no        3        2h ago  tssh -s 0e28e1 host

Only `tssh-` sessions are listed, so your other tmux sessions stay out of
the way. To join one back, run its REJOIN command, or let tssh ask:

    $ tssh -s host
        SESSION      ATTACHED  WINDOWS  ACTIVE
    1)  tssh-77c1a0  yes       1        now
    2)  tssh-work    no        2        5m ago
    3)  tssh-0e28e1  no        3        2h ago
    Resume which session? [1-3] 3

The list comes over the same connection that then attaches, so you log in
once.

`ATTACHED yes` can be a dead laptop that the server hasn't noticed yet.

## Agent forwarding

With `-A`, shells in the session use `~/.cache/tssh/agent-<backend>-<session>`,
a symlink that tssh points at the live forwarded agent after each reconnect.
`ssh-add -l` keeps working in old shells.

If several machines are attached to one session, the most recent one's
agent is used.

## Install

    cargo build --release
    cp target/release/tssh ~/.local/bin/

Linux and macOS.

## Completion

    source <(tssh --completions zsh)     # ~/.zshrc, after compinit
    source <(tssh --completions bash)    # ~/.bashrc
    tssh --completions fish | source     # fish

## Options

    -s, --session [NAME]   join or create tssh-NAME [A-Za-z0-9_-]; no NAME: choose
    -b, --backend NAME     tmux (default), screen, zellij; see Config
        --list             list tssh sessions on the host
        --completions SH   print completion script (bash, zsh, fish, ...)

Everything else goes to ssh. Because tssh takes `-s` and `-b`, ssh's own
`-s` and `-b` are not available (use `-o BindAddress=...` for `-b`).
`-L -R -D -W -N -f -O -M` are rejected.

## Config

`~/.config/tssh/config.toml` (or `$XDG_CONFIG_HOME/tssh/config.toml`):

    backend = "zellij"

    [host.office333]
    backend = "tmux"

`backend` is the default for `-b`. A `[host.NAME]` section matches the
host as you type it, or the part after `user@`. `-b` beats the host
section, which beats the top level. Unknown keys are an error.

## Limits

- Port forwarding is not supported. Old and new connections overlap during
  a switch, so a forward would fail to bind or vanish.
- Keystrokes typed into a link that then dies may be lost. They are not
  replayed, since tssh can't know whether the server got them.
- The server side runs your login shell, so your rc files are read on every
  reconnect. A slow rc means slower reconnects.

## Debugging

    TSSH_LOG=/tmp/tssh.log tssh host

## Tests

    cargo test
    tests/e2e.sh             # needs tmux, python3, script(1); no ssh server
    tests/backends.sh        # the same core flow on tmux, screen and zellij

## Compared to

**mosh** runs its own protocol over UDP, so it needs `mosh-server`
installed on the server and UDP ports (60000-61000) open. In return it
survives network changes without reconnecting, and it echoes your typing
locally, which feels much better on a slow link. But it keeps the screen
state itself, so your terminal's scrollback doesn't work. There's no
agent forwarding, and you can't reattach to a mosh session from another
machine. tssh needs nothing on the server but `sh` and tmux. Scrollback
and `-A` work as with ssh, and the session is a normal tmux session you
can rejoin from anywhere. What it doesn't have is mosh's local echo, and
it takes ssh's keepalive (6-8 seconds) to notice a dead link.

**Eternal Terminal** (`et`) keeps a TCP session alive across reconnects,
with an `etserver` daemon that has to be installed and running on the
server, listening on its own port (2022 by default). tssh has no daemon and
no extra port: everything goes over your normal ssh, with your
`~/.ssh/config`, ProxyJump and keys. It supports port forwarding, which tssh
doesn't.

**autossh** restarts ssh when it dies. It was built to keep tunnels up.
`autossh -t host tmux attach` gets you back into tmux, but tssh adds what
that misses: shells in the session keep a working agent after a reconnect
(with plain ssh their `SSH_AUTH_SOCK` points at a socket that died with
the old connection), each invocation gets its own session, `--list` and
`-s` show what's there and rejoin it, and the server side runs your real
login shell.

**ssh and tmux by hand** (`ssh -t host tmux new -A -s main`) is what tssh
automates: reconnecting when the link drops, the agent in old panes, and
finding your sessions again afterwards.

## License

MIT
