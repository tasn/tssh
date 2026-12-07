#!/bin/bash
# Checks the bash completion wrapper against a stub of bash-completion's ssh
# completer: tssh's options must be stripped before delegating, the cursor index
# remapped, and ssh options that tssh rejects filtered out.
# Usage: tests/bash-completion.sh [path/to/tssh]
TSSH=${1:-$(dirname "$0")/../target/debug/tssh}
_comp_cmd_ssh() {
  GOT="$COMP_CWORD|${COMP_WORDS[*]}|$COMP_LINE|$COMP_POINT|$*"
  COMPREPLY=(-A -L -R -D -s -b -t -T -p alpha bravo)
}
# shellcheck source=/dev/null
source <("$TSSH" --completions bash)
fails=0
t() { # EXPECTED_REPLY EXPECTED_SSH_VIEW WORDS... (cursor on the last word)
  local want=$1 view=$2
  shift 2
  COMP_WORDS=("$@") COMP_CWORD=$(($# - 1)) COMP_LINE="$*" COMP_POINT=${#COMP_LINE} COMPREPLY=() GOT=-
  _tssh
  if [[ "${COMPREPLY[*]}" == "$want" && "$GOT" == "$view" ]]; then
    echo "ok   $*"
  else
    echo "FAIL $*"; echo "     reply: '${COMPREPLY[*]}' (want '$want')"; echo "     ssh saw: '$GOT' (want '$view')"
    fails=$((fails + 1))
  fi
}
hosts='-A -p alpha bravo'
t "$hosts" '1|ssh al|ssh al|6|ssh al ssh' tssh al
t 'tmux screen zellij' - tssh -b ''
t 'screen' - tssh --backend = sc
t "$hosts" '1|ssh al|ssh al|6|ssh al ssh' tssh -s work al
t "$hosts" '3|ssh -p 22 al|ssh -p 22 al|12|ssh al 22' tssh --session = work -p 22 al
t "$hosts" '2|ssh -A -|ssh -A -|8|ssh - -A' tssh -A -b tmux --resume 0123456789abcdef -
t "$hosts" '1|ssh al|ssh al|6|ssh al ssh' tssh --resume al
t "$hosts" '2|ssh -A al|ssh -A al|9|ssh al -A' tssh --resume -A al
t '--session' - tssh --se
t '' - tssh -s ''
t 'bash zsh' - tssh --completions ''
[ "$fails" -eq 0 ] && echo "all passed"
[ "$fails" -eq 0 ]
