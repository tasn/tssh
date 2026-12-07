# tssh server helper (POSIX sh). Cached at ~/.cache/tssh/helper-<hash>.sh and run as:
#   sh helper.sh prepare ID BACKEND SESSION NONCE FRESH   (stdin/stdout: the ssh pty)
#   sh helper.sh release ID BACKEND SESSION
#   sh helper.sh list BACKEND NONCE   (tab-separated: name windows attached activity)
# Exit codes: 3 = helper error. Never 255 (reserved by ssh for connection errors).
# Keep this file free of "\r" and of lines longer than ~1000 bytes: it is uploaded
# line by line over a tty in canonical mode.

set -u
umask 077
DIR=$HOME/.cache/tssh
LOCK=
mkdir -p "$DIR" 2>/dev/null || { echo "tssh-helper: cannot create $DIR" >&2; exit 3; }

die() { echo "tssh-helper: $*" >&2; exit 3; }
valid_id() { case $1 in '' | *[!0-9a-f]*) return 1 ;; esac; }
valid_name() { case $1 in '' | *[!A-Za-z0-9_-]*) return 1 ;; esac; }

unlock() {
  [ -n "$LOCK" ] && rmdir "$LOCK" 2>/dev/null
  LOCK=
}
trap unlock EXIT
trap 'exit 1' HUP INT TERM

# Short critical sections only; never held while waiting for the client.
lock() {
  LOCK=$DIR/$ID.lock
  n=0
  while ! mkdir "$LOCK" 2>/dev/null; do
    n=$((n + 1))
    if [ "$n" -ge 50 ]; then
      rmdir "$LOCK" 2>/dev/null # stale (holder died): break it
      n=0
    fi
    sleep 0.1
  done
}

# Is PID a multiplexer client (guards against PID reuse)?
is_mux() {
  c=$(ps -p "$1" -o comm= 2>/dev/null) || return 1
  case $c in *tmux* | *screen* | *SCREEN* | *zellij*) return 0 ;; esac
  return 1
}

kick_ghost() {
  f=$DIR/$ID.pid
  [ -f "$f" ] || return 0
  pid=$(cat "$f" 2>/dev/null)
  case $pid in '' | *[!0-9]*) ;; *)
    if [ "$pid" != "$$" ] && is_mux "$pid"; then
      kill -HUP "$pid" 2>/dev/null
      i=0
      while [ "$i" -lt 10 ] && kill -0 "$pid" 2>/dev/null; do
        sleep 0.1
        i=$((i + 1))
      done
      kill -KILL "$pid" 2>/dev/null
    fi
    ;;
  esac
  rm -f "$f"
}

# ---- agent forwarding -------------------------------------------------------
# Every shell in the session sees SSH_AUTH_SOCK=$ALINK, a symlink we repoint to
# a live forwarded socket. A new invocation (FRESH=1) takes the link; a reconnect
# of the owning invocation repoints it; others take it only if it is dead.

agent_init() {
  # The forwarded socket, as sshd set it (saved before the login shell's rc files
  # could change SSH_AUTH_SOCK).
  REAL_SOCK=${TSSH_FWD_SOCK-${SSH_AUTH_SOCK:-}}
  unset TSSH_FWD_SOCK
  ALINK=$DIR/agent-$B-$S
  ARECS=$DIR/agentrec-$B-$S
  SSH_AUTH_SOCK=$ALINK
  export SSH_AUTH_SOCK
}

agent_point() { # SOCK OWNER_ID
  ln -s "$1" "$ALINK.$$" 2>/dev/null &&
    mv -f "$ALINK.$$" "$ALINK" &&
    echo "$2" >"$ALINK.owner"
  rm -f "$ALINK.$$"
}

agent_take() {
  if [ -z "$REAL_SOCK" ] || [ ! -S "$REAL_SOCK" ]; then
    rm -f "$ARECS.$ID"
    return 0
  fi
  echo "$REAL_SOCK" >"$ARECS.$ID"
  owner=$(cat "$ALINK.owner" 2>/dev/null)
  if [ "$FRESH" = 1 ] || [ "$owner" = "$ID" ] || [ ! -S "$ALINK" ]; then
    agent_point "$REAL_SOCK" "$ID"
  fi
}

# Owner is leaving: hand the link to another live connection, if any.
agent_handoff() {
  rm -f "$ARECS.$ID"
  owner=$(cat "$ALINK.owner" 2>/dev/null)
  [ "$owner" = "$ID" ] || return 0
  for r in "$ARECS".*; do
    [ -f "$r" ] || continue
    oid=${r##*.}
    sock=$(cat "$r" 2>/dev/null)
    p=$(cat "$DIR/$oid.pid" 2>/dev/null) || continue
    if [ -S "$sock" ] && kill -0 "$p" 2>/dev/null; then
      agent_point "$sock" "$oid"
      return 0
    fi
  done
}

# ---- backends ---------------------------------------------------------------

# SESSION is either a shared, named session (tssh -s NAME) or the invocation's
# own tssh-<ID>; either way all clients attach to the session itself. Sessions
# used through tssh are tagged @tssh=1, which is what "tssh --list" shows.
tmux_ensure() {
  tmux has-session -t "=$S" 2>/dev/null ||
    tmux new-session -d -s "$S" || die "cannot create tmux session $S"
  tmux set-option -t "$S:" @tssh 1 >/dev/null 2>&1
}
tmux_attach() { exec tmux attach-session -t "=$S"; }

screen_ensure() {
  screen -ls 2>/dev/null | grep -q "[0-9]\.$S[[:space:]]" ||
    screen -dmS "$S" || die "cannot create screen session $S"
}
screen_attach() { exec screen -x "$S"; }

zellij_ensure() { :; }
zellij_attach() { exec zellij attach -c "$S"; }

# ---- GC ---------------------------------------------------------------------

gc() {
  for f in "$DIR"/*.pid; do
    [ -f "$f" ] || continue
    p=$(cat "$f" 2>/dev/null)
    kill -0 "$p" 2>/dev/null || rm -f "$f"
  done
  for f in "$DIR"/agentrec-*; do
    [ -f "$f" ] || continue
    [ -f "$DIR/${f##*.}.pid" ] || rm -f "$f"
  done
  # Old helper versions (ours is touched on every prepare).
  touch "$0" 2>/dev/null
  find "$DIR" -name 'helper-*.sh' -mtime +30 -exec rm -f {} + 2>/dev/null
}

check_args() {
  valid_id "$ID" || die "bad connection id"
  [ -z "${NONCE+x}" ] || valid_id "$NONCE" || die "bad nonce"
  case ${FRESH-0} in 0 | 1) ;; *) die "bad flag" ;; esac
  valid_name "$S" || die "bad session name"
  case $B in tmux | screen | zellij) ;; *) die "bad backend $B" ;; esac
}

# ---- commands ---------------------------------------------------------------

# sshd runs a command through a plain "$SHELL -c", unlike an interactive login.
# Re-run inside the user's shell as a login + interactive shell, so profile and rc
# files load exactly as with "ssh host", and tmux runs in that environment.
cmd_prepare() {
  [ $# -eq 5 ] || die "usage: prepare ID BACKEND SESSION NONCE FRESH"
  ID=$1 B=$2 S=$3 NONCE=$4 FRESH=$5
  check_args
  TSSH_FWD_SOCK=${SSH_AUTH_SOCK:-}
  export TSSH_FWD_SOCK
  exec "${SHELL:-/bin/sh}" -l -i -c "exec sh '$0' login-prepare $*"
}

cmd_login_prepare() {
  [ $# -eq 5 ] || die "usage: login-prepare ID BACKEND SESSION NONCE FRESH"
  ID=$1 B=$2 S=$3 NONCE=$4 FRESH=$5
  check_args
  command -v "$B" >/dev/null 2>&1 || die "$B is not installed on this server"
  agent_init
  lock
  "${B}_ensure"
  unlock
  gc

  stty -echo 2>/dev/null
  echo "TSSH-READY $NONCE"
  # Lines typed ahead by the user (e.g. after a password prompt) are skipped:
  # only "go NONCE" / "abort NONCE" from the client count. EOF means abort.
  while :; do
    IFS= read -r answer || exit 0
    case $answer in
    "go $NONCE"*) break ;;
    "abort $NONCE"*) exit 0 ;;
    esac
  done

  lock
  kick_ghost
  agent_take
  echo "$$" >"$DIR/$ID.pid"
  unlock
  stty echo 2>/dev/null
  echo "TSSH-ATTACH $NONCE"
  "${B}_attach"
}

cmd_release() {
  [ $# -eq 3 ] || die "usage: release ID BACKEND SESSION"
  ID=$1 B=$2 S=$3
  check_args
  agent_init
  lock
  agent_handoff
  rm -f "$DIR/$ID.pid"
  unlock
}

# Sessions tssh knows about, between markers (rc files may print to stdout).
# Runs in the login shell like prepare, so PATH finds the multiplexer.
cmd_list() {
  [ $# -eq 2 ] || die "usage: list BACKEND NONCE"
  B=$1 NONCE=$2
  valid_id "$NONCE" || die "bad nonce"
  case $B in tmux | screen | zellij) ;; *) die "bad backend $B" ;; esac
  exec "${SHELL:-/bin/sh}" -l -i -c "exec sh '$0' login-list $*" </dev/null 2>/dev/null
}

cmd_login_list() {
  B=$1 NONCE=$2
  tab=$(printf '\t')
  echo "TSSH-LIST $NONCE $(date +%s)"
  case $B in
  tmux)
    # Space-separated (tmux turns tabs into "_"); tagged names are [A-Za-z0-9_-].
    tmux list-sessions -F '#{@tssh} #{session_windows} #{session_attached} #{session_activity} #{session_name}' 2>/dev/null |
      while read -r t w a act name; do
        [ "$t" = 1 ] && echo "$name$tab$w$tab$a$tab$act"
      done
    ;;
  screen)
    screen -ls 2>/dev/null | awk -v t="$tab" '$1 ~ /^[0-9]+\.tssh-/ {
      n = $1; sub(/^[0-9]+\./, "", n); print n t "-" t (/\(Attached\)/ ? 1 : 0) t "-" }'
    ;;
  zellij)
    zellij list-sessions -s 2>/dev/null | awk -v t="$tab" '/^tssh-/ { print $1 t "-" t "-" t "-" }'
    ;;
  esac
  echo "TSSH-LIST-END $NONCE"
}

cmd=${1:-}
[ $# -gt 0 ] && shift
case $cmd in
prepare) cmd_prepare "$@" ;;
login-prepare) cmd_login_prepare "$@" ;;
release) cmd_release "$@" ;;
list) cmd_list "$@" ;;
login-list) cmd_login_list "$@" ;;
*) die "unknown command: $cmd" ;;
esac
