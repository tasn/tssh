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
tssh keeps retrying. Ctrl-C quits.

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
    tssh -s work host    attach to (or create) session "work"; any session
                         on the server, tssh doesn't own or list it
    tssh --resume <id> host
                         reattach to an earlier invocation's session

tssh never kills sessions. Detach (`C-b d`) and the session stays on the
server, as with plain tmux. To see what's there before connecting:

    $ tssh --list host
    SESSION                WINDOWS  ATTACHED  ACTIVE  REJOIN
    tssh-0e28e1ccdae8673a  3        no        2h ago  tssh --resume 0e28e1ccdae8673a host
    tssh-77c1a0e4b2d95f10  1        yes       now     tssh --resume 77c1a0e4b2d95f10 host

Only sessions tssh created are listed. To join one back, run its REJOIN
command:

    tssh --resume 0e28e1ccdae8673a host

`ATTACHED yes` can be a dead laptop that the server hasn't noticed yet.
Rejoining with `--resume` disconnects it.

To hand an existing session over to tssh, rename it to `tssh-` and 16 hex
digits on the server:

    tmux rename-session -t work tssh-$(od -An -N8 -tx1 /dev/urandom | tr -d ' \n')

It then shows up in `--list`, and `tssh --resume <id> host` rejoins it.

## Agent forwarding

With `-A`, shells in the session use `~/.cache/tssh/agent-<backend>-<session>`,
a symlink that tssh points at the live forwarded agent after each reconnect.
`ssh-add -l` keeps working in old shells.

If several machines are attached to one session, the most recent one's
agent is used. Panes that existed before tssh managed the session have the
old path. Fix each once with:

    export SSH_AUTH_SOCK=~/.cache/tssh/agent-tmux-<session>

## Install

    cargo build --release
    cp target/release/tssh ~/.local/bin/

Linux and macOS. On macOS, network-change detection is not implemented yet;
the other checks still trigger reconnects.

## Completion

    source <(tssh --completions zsh)     # ~/.zshrc, after compinit
    source <(tssh --completions bash)    # ~/.bashrc, needs bash-completion

## Options

    -s, --session NAME     named session [A-Za-z0-9_-]
    -b, --backend NAME     tmux (default), screen, zellij; see Config
        --resume ID        reattach as an earlier invocation
        --list             list tssh sessions on the host
        --completions SH   print completion script (zsh, bash)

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
    tests/bash-completion.sh
