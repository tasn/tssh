//! `tssh --completions zsh|bash`: shell completion that delegates to ssh's own
//! completion (hosts from ssh_config/known_hosts, ssh's options), after handling
//! tssh's options and removing them from the command line ssh's completer sees.

pub const ZSH: &str = r#"# tssh completion for zsh. Load after compinit:
#   source <(tssh --completions zsh)
_tssh() {
  local prev=${words[CURRENT-1]}
  case $prev in
    -b|--backend) _values 'backend' tmux screen zellij; return ;;
    -s|--session) _message 'session name'; return ;;
    --completions) _values 'shell' zsh bash; return ;;
  esac
  case $PREFIX in
    --backend=*) compset -P '*='; _values 'backend' tmux screen zellij; return ;;
    --*=*) return ;;
    --*)
      compadd -- --session --backend --resume --list --help --version --completions
      return ;;
  esac
  # Hand ssh's completer the command line without tssh's own options.
  local -a w
  local i=2 cur=$CURRENT
  w=(ssh)
  while (( i <= $#words )); do
    if (( i < CURRENT )); then
      case $words[i] in
        -s|-b|--session|--backend)
          (( i += 2, cur -= 2 )); (( cur < 2 )) && cur=2; continue ;;
        --resume)
          # The ID is optional.
          if (( i + 1 < CURRENT )) && [[ $words[i+1] =~ '^[0-9a-f]{16}$' ]]; then
            (( i += 2, cur -= 2 ))
          else
            (( i++, cur-- ))
          fi
          continue ;;
        --session=*|--backend=*|--resume=*)
          (( i++, cur-- )); continue ;;
      esac
    fi
    w+=("$words[i]")
    (( i++ ))
  done
  words=("${w[@]}")
  CURRENT=$cur
  local service=ssh
  _ssh "$@"
}
# ssh options that tssh takes over or rejects.
zstyle ':completion:*:*:tssh:*:options' ignored-patterns '-[LRDWNfOMbstT]'
compdef _tssh tssh
"#;

pub const BASH: &str = r#"# tssh completion for bash (needs bash-completion). Add to ~/.bashrc:
#   source <(tssh --completions bash)
_tssh() {
  local cword=$COMP_CWORD cur=${COMP_WORDS[COMP_CWORD]} prev=${COMP_WORDS[COMP_CWORD-1]}
  # bash splits --opt=value at "=" (COMP_WORDBREAKS).
  if [[ $cur == = ]]; then cur=; elif [[ $prev == = ]]; then prev=${COMP_WORDS[COMP_CWORD-2]}; fi
  case $prev in
    -b|--backend) COMPREPLY=($(compgen -W 'tmux screen zellij' -- "$cur")); return ;;
    -s|--session) COMPREPLY=(); return ;;
    --completions) COMPREPLY=($(compgen -W 'bash zsh' -- "$cur")); return ;;
  esac
  if [[ $cur == --* ]]; then
    COMPREPLY=($(compgen -W '--session --backend --resume --list --help --version --completions' -- "$cur"))
    return
  fi

  if ! declare -F _comp_cmd_ssh >/dev/null && ! declare -F _ssh >/dev/null; then
    _comp_load ssh 2>/dev/null || _completion_loader ssh 2>/dev/null ||
      __load_completion ssh 2>/dev/null
  fi
  local fn
  if declare -F _comp_cmd_ssh >/dev/null; then fn=_comp_cmd_ssh
  elif declare -F _ssh >/dev/null; then fn=_ssh
  else COMPREPLY=($(compgen -A hostname -- "$cur")); return
  fi

  # Rebuild the command line without tssh's own options (cursor assumed at the
  # end of the current word) and hand it to ssh's completer.
  local -a w=(ssh)
  local i n=${#COMP_WORDS[@]} newc=1
  for ((i = 1; i < n; i++)); do
    if ((i < cword)); then
      case ${COMP_WORDS[i]} in
        -s|-b|--session|--backend)
          if [[ ${COMP_WORDS[i+1]} == = ]]; then ((i += 2)); else ((i += 1)); fi
          continue ;;
        --resume)
          # The ID is optional.
          if ((i + 1 < cword)) && [[ ${COMP_WORDS[i+1]} =~ ^[0-9a-f]{16}$ ]]; then ((i += 1)); fi
          continue ;;
        --session=*|--backend=*|--resume=*) continue ;;
      esac
    fi
    ((i == cword)) && newc=${#w[@]}
    w+=("${COMP_WORDS[i]}")
  done
  local COMP_WORDS=("${w[@]}") COMP_CWORD=$newc
  local COMP_LINE="${w[*]:0:newc+1}"
  local COMP_POINT=${#COMP_LINE}
  "$fn" ssh "${w[newc]}" "${w[newc-1]}"

  # Drop ssh options that tssh takes over or rejects.
  local -a keep=()
  local r
  for r in "${COMPREPLY[@]}"; do
    case $r in -[LRDWNfOMbstT]|-[LRDWNfOMbstT]" ") ;; *) keep+=("$r") ;; esac
  done
  COMPREPLY=("${keep[@]}")
}
complete -F _tssh tssh
"#;
