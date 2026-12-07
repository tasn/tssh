# tssh

ssh into a tmux session that survives network changes, dropped connections
and laptop sleep.

    tssh -A myhost

tssh runs your normal `ssh`, so `~/.ssh/config`, ProxyJump, keys, the agent
and known_hosts work as usual. The server needs `sh` and tmux (or screen, or
zellij). Nothing is installed: no daemon, no open ports, no root.

## How it works

When the connection looks broken, tssh opens a new ssh connection in the
background. If the old one recovers first, the new one is dropped.
Otherwise tssh switches to the new one and reattaches. tssh checks for
trouble on:

- a network change (Linux)
- wake from sleep
- a keystroke that gets no reply
- `SIGCONT`, `SIGUSR1`
- ssh exiting

While there is no connection, a status line shows on the bottom row and
tssh keeps retrying. Ctrl-C quits. If tssh gives up (Ctrl-C, or the login
fails, e.g. a security key that isn't there after wake), the session stays
on the server and tssh prints how to get back to it:

    tssh: authentication failed
    To rejoin run: tssh --resume 0e28e1ccdae8673a -A host

Both ends are plain ssh: tssh runs your `ssh` client, and on the server it
is your normal sshd and login shell. Each connection is `ssh -tt host
<command>`. The work on the server is done by a small POSIX sh script,
kept in `~/.cache/tssh/helper-<hash>.sh`. On first connect the command is
a short snippet that checks for the script and, if it's missing, reads it
over the same connection. Reconnects just run `sh ~/.cache/tssh/helper-<hash>.sh`.
The script re-runs itself in your login shell (`$SHELL -l -i`, so your
profile and rc files load as with plain ssh), makes sure the session
exists, waits for tssh's go-ahead, and then `exec`s `tmux attach`.

## Sessions

    tssh host            new session per invocation, named tssh-<id>
    tssh -s work host    attach to (or create) the shared session tssh-work
    tssh --resume <id> host
                         reattach to an earlier invocation's session
    tssh --resume host   choose one of the host's tssh sessions

tssh never kills sessions. Detach (`C-b d`) and the session stays on the
server, as with plain tmux. To see what's there before connecting:

    $ tssh --list host
    SESSION                ATTACHED  WINDOWS  ACTIVE  REJOIN
    tssh-77c1a0e4b2d95f10  yes       1        now     tssh --resume 77c1a0e4b2d95f10 host
    tssh-work              no        2        5m ago  tssh -s work host
    tssh-0e28e1ccdae8673a  no        3        2h ago  tssh --resume 0e28e1ccdae8673a host

Only `tssh-` sessions are listed, so your other tmux sessions stay out of
the way. To join one back, run its REJOIN command, or let tssh ask:

    $ tssh --resume host
        SESSION                ATTACHED  WINDOWS  ACTIVE
    1)  tssh-77c1a0e4b2d95f10  yes       1        now
    2)  tssh-work              no        2        5m ago
    3)  tssh-0e28e1ccdae8673a  no        3        2h ago
    Resume which session? [1-3] 3

The list comes over the same connection that then attaches, so you log in
once.

`ATTACHED yes` can be a dead laptop that the server hasn't noticed yet.
Rejoining with `--resume` disconnects it.

To hand an existing tmux session over to tssh, give it the `tssh-` prefix
on the server:

    tmux rename-session -t work tssh-work

It then shows up in `--list`, and `tssh -s work host` joins it.

## Agent forwarding

With `-A`, shells in the session use `~/.cache/tssh/agent-<backend>-<session>`,
a symlink that tssh points at the live forwarded agent after each reconnect.
`ssh-add -l` keeps working in old shells.

If several machines are attached to one session, the most recent one's
agent is used. Panes that existed before tssh managed the session have the
old path. Fix each once with:

    export SSH_AUTH_SOCK=~/.cache/tssh/agent-tmux-tssh-<name>

## Install

    cargo build --release
    cp target/release/tssh ~/.local/bin/

Linux and macOS. On macOS, network-change detection is not implemented yet;
the other checks still trigger reconnects.

## Completion

    source <(tssh --completions zsh)     # ~/.zshrc, after compinit
    source <(tssh --completions bash)    # ~/.bashrc
    tssh --completions fish | source     # fish

## Options

    -s, --session NAME     shared session tssh-NAME [A-Za-z0-9_-]
    -b, --backend NAME     tmux (default), screen, zellij; see Config
        --resume [ID]      reattach as an earlier invocation; no ID: choose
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
