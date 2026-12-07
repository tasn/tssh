#!/bin/sh
# End-to-end tests for tssh without a real ssh server: tests/fake-ssh runs the
# "remote" side locally (relaying through its own pty, like sshd), and tssh runs
# inside a throwaway tmux server ("outer") so we can type into it and read the screen.
# Needs: tmux, python3, util-linux script. Usage: tests/e2e.sh [path/to/tssh]
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
TSSH=${1:-$ROOT/target/debug/tssh}
W=$(mktemp -d "${TMPDIR:-/tmp}/tssh-e2e.XXXXXX")
mkdir -p "$W/home" "$W/tmux" "$W/agents"
export HOME="$W/home" TMUX_TMPDIR="$W/tmux" SHELL=/bin/sh
export TSSH_SSH="$ROOT/tests/fake-ssh" TSSH_LOG="$W/tssh.log" FAKE_SSH_LOG="$W/ssh.log"
export FAKE_AGENT_DIR="$W/agents" FAKE_SSH_FAIL_FILE="$W/fail" FAKE_SSH_DENY_BATCH_FILE="$W/deny"
unset TMUX TMUX_PANE
C=$HOME/.cache/tssh
O() { tmux -L outer -f /dev/null "$@"; }
I() { tmux "$@"; }
screen_of() { O capture-pane -p -t "$1"; }
fails=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }
# Wait up to $2 seconds for a shell condition.
wait_for() {
  i=0
  while [ "$i" -lt $(($2 * 10)) ]; do
    eval "$1" && return 0
    sleep 0.1
    i=$((i + 1))
  done
  return 1
}
cleanup() {
  O kill-server 2>/dev/null
  I kill-server 2>/dev/null
  pkill -f "$W/agents" 2>/dev/null
  rm -rf "$W"
}
trap cleanup EXIT
start() { # NAME ARGS...
  n=$1
  shift
  O new-session -d -x 100 -y 30 -s "$n" "$TSSH $*; echo EXITED \$?; sleep 600"
}
# The relay process (fake ssh, or the script(1) it execs) for a session name.
relay_pid() {
  ps -eo pid=,args= | grep -E "^ *[0-9]+ (/bin/sh [^ ]*fake-ssh|script -qefc) " |
    grep "tmux $1 " | awk '{print $1}' | head -1
}
type_line() { O send-keys -t "$1" "$2" Enter; }
logs() { cat "$TSSH_LOG"; }

echo "workdir: $W"

# 1. First join uploads the helper in-band and attaches.
start a -A host -s main
check "first join attaches" "wait_for 'I ls 2>/dev/null | grep -q \"main-.*(attached)\"' 5"
check "helper uploaded to cache" "ls $C/helper-*.sh >/dev/null 2>&1"
check "cached helper identical to embedded" "cmp -s $C/helper-*.sh $ROOT/src/helper.sh"
type_line a 'echo SOCK=$SSH_AUTH_SOCK'
check "pane sees the stable agent link" "wait_for 'screen_of a | grep -q \"SOCK=$C/agent-tmux-main\"' 3"
check "agent link points at a live socket" "[ -S $C/agent-tmux-main ]"

# 2. Hang: freeze the relay, type, expect a switch.
first_sock=$(readlink "$C/agent-tmux-main")
kill -STOP -"$(relay_pid main)"
type_line a 'echo typed-into-hang'
check "unanswered input triggers switch" "wait_for 'grep -q \"switching to conn 2 (Some(Unanswered))\" $TSSH_LOG' 5"
check "attached again" "wait_for '[ \$(grep -c \"^.* attached\$\" $TSSH_LOG) -ge 2 ]' 3"
type_line a 'clear; echo alive-after-hang'
check "session usable after switch" "wait_for 'screen_of a | grep -q \"^alive-after-hang\"' 3"
check "agent link repointed" "[ \"\$(readlink $C/agent-tmux-main)\" != \"$first_sock\" ] && [ -S $C/agent-tmux-main ]"
check "only rejoin skipped bootstrap" "[ \$(grep -c 'bootstrap=false' $TSSH_LOG) -ge 1 ]"

# 3. Dead link with the network down, then back.
touch "$W/fail"
kill -9 "$(relay_pid main)"
check "status line shown while down" "wait_for 'screen_of a | grep -q \"reconnecting to host\"' 3"
rm -f "$W/fail"
check "reconnects when network returns" "wait_for 'grep -q \"switching to .*(Some(Dead))\" $TSSH_LOG' 6"
type_line a 'clear; echo alive-after-outage'
check "session usable after outage" "wait_for 'screen_of a | grep -q \"^alive-after-outage\"' 3"

# 4. False alarm while output is flowing: candidate aborted.
type_line a 'while :; do echo tick; sleep 0.1; done'
sleep 0.5
kill -USR1 "$(pgrep -x tssh | head -1)"
check "busy active: candidate aborted" "wait_for 'grep -q \"aborting candidate\" $TSSH_LOG' 4"
O send-keys -t a C-c

# 5. A second invocation on the same session owns the agent; A's reconnect doesn't steal it.
start b -A host -s main
check "second invocation attaches" "wait_for '[ \$(I ls | grep -c \"main-.*(attached)\") -eq 2 ]' 5"
b_id=$(cat "$C/agent-tmux-main.owner")
kill -USR1 "$(pgrep -x tssh | head -1)"
sleep 1.5
check "first invocation's reconnect keeps B as owner" "[ \"\$(cat $C/agent-tmux-main.owner)\" = $b_id ]"
O send-keys -t b C-b d
check "detach exits 0" "wait_for 'screen_of b | grep -q \"EXITED 0\"' 4"
check "detach removes B's grouped session" "! I ls | grep -q \"main-$b_id\""
check "agent link handed back to A" "[ \"\$(cat $C/agent-tmux-main.owner)\" != $b_id ] && [ -S $C/agent-tmux-main ]"

# 6. Cached helper deleted: rejoin falls back to bootstrap.
rm -f "$C"/helper-*.sh
: >"$TSSH_LOG"
kill -USR1 "$(pgrep -x tssh | head -1)"
check "missing cache re-bootstraps" "wait_for 'grep -q \"uploading helper\" $TSSH_LOG && grep -q \"^.* attached\$\" $TSSH_LOG' 5"

# 7. Batch auth failure: one foreground attempt shows the prompt.
touch "$W/deny"
kill -9 "$(relay_pid main)"
check "password prompt shown" "wait_for 'screen_of a | grep -q \"password:\"' 5"
: >"$TSSH_LOG"
O send-keys -t a 'secret' Enter
type_line a 'typed-ahead before attach' # must not abort the attach (it is discarded)
rm -f "$W/deny"
wait_for 'grep -q "^.* attached$" $TSSH_LOG' 4
type_line a 'clear; echo alive-after-password'
check "attached after password" "wait_for 'screen_of a | grep -q \"^alive-after-password\"' 4"

# 8. Errors at startup behave like ssh.
touch "$W/fail"
start e1 host
check "unreachable at startup exits 255" "wait_for 'screen_of e1 | grep -q \"EXITED 255\"' 4"
rm -f "$W/fail"
start e2 -b zellij host
check "missing backend exits 3 with message" "wait_for 'screen_of e2 | grep -q \"EXITED 3\"' 4 && screen_of e2 | grep -q 'zellij is not installed'"

# 9. Shell exit ends tssh cleanly.
start x host -s solo
wait_for 'I ls 2>/dev/null | grep -q "solo-.*(attached)"' 5
type_line x 'exit 0'
check "shell exit ends tssh with 0" "wait_for 'screen_of x | grep -q \"EXITED 0\"' 4"

echo
if [ "$fails" -eq 0 ]; then echo "all passed"; else echo "$fails failed (log: kept below)"; logs | tail -30; fi
[ "$fails" -eq 0 ]
