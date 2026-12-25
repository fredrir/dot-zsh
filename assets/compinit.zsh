_dot_zsh_dump() {
  REPLY= mode=ask
  while [[ $# -gt 0 && $1 == -[dDiuCw] ]]; do
    case $1 in
      -d)
        shift
        (( $# )) || break
        [[ $1 != -* ]] || return 1
        REPLY=$1
        shift
        ;;
      -i) mode=ign; shift ;;
      -u) mode=use; shift ;;
      *) return 1 ;;
    esac
  done
  (( ! $# )) || return 1
  [[ -n $REPLY ]] || REPLY=${ZDOTDIR:-$HOME}/.zcompdump
}

_dot_zsh_dump_current() {
  emulate -L zsh
  setopt extendedglob
  local clock='%D{%s}' REPLY mode text head from to dir
  local -a parts missing dirs settled loose files line
  local -A counted
  local -i now=${(%)clock} age
  unset _dot_zsh_dump_began
  [[ ${functions[compinit]-} == 'builtin autoload -X'* ]] || return
  [[ ${functions[compaudit]-builtin autoload -X} == 'builtin autoload -X'* ]] || return
  _dot_zsh_dump "${@:3}" || return
  typeset -ga _dot_zsh_dump_began
  _dot_zsh_dump_began=($now $mode "$REPLY" "$1" $+builtins[zstat] $+functions[getent] "${functions[getent]-}" "$2")
  [[ -f $REPLY && -r $REPLY.fpath && ! $REPLY -nt $REPLY.fpath ]] || return
  text=$(<$REPLY.fpath)
  parts=("${(@ps:\n\n:)text}")
  head=$parts[1]
  [[ $#parts -eq 6 && $parts[6] == end && ${head%%$'\n'*} == <-> ]] || return
  [[ ${head#*$'\n'} == "$ZSH_VERSION $mode $UID $EUID $EGID ${LOGNAME-}"$'\n'"${(q)1} ${(q)2}"$'\n'"${(F)fpath}" ]] || return
  (( (age = now - ${head%%$'\n'*}) >= 0 )) || return
  missing=(${(f)parts[2]})
  missing=($^missing(N-/))
  (( ! $#missing )) || return
  missing=(${(f)parts[2]})
  dirs=(${fpath:|missing})
  line=(${(f)parts[5]})
  IFS=$' \t' read -rA files < $REPLY
  [[ $#line -eq $#dirs && -z ${line:#<->} ]] || return
  [[ $files[2] == $(( ${(j:+:)line:-0} )) && $files[4] == $ZSH_VERSION ]] || return
  settled=($^fpath(N-/cs+${age}ms+${age}))
  if [[ "${(F)settled}" != "${(F)dirs}" ]]; then
    counted=(${dirs:^line})
    for dir in ${dirs:|settled}; do
      files=($dir/^([^_]*|*~|*.zwc)(N))
      [[ -d $dir && $#files -eq $counted[$dir] ]] || return
      [[ $mode == use ]] && continue
      files=($dir/^([^_]*|*~)(N-^u0u$EUID))
      (( ! $#files )) || return
    done
  fi
  for from to in ${(f)parts[3]}; do
    [[ $from -ef $to ]] || return
  done
  if [[ $mode != use ]]; then
    loose=(${(f)parts[4]})
    missing=($fpath ${(u)fpath:h})
    settled=($^missing(N-f:g+w:,-f:o+w:,-^u0u$EUID))
    [[ "${(F)settled}" == "${(F)${(@)missing:*loose}}" ]] || return
    if (( $#loose )); then
      missing=($^settled(N-cs+${age}ms+${age}))
      [[ $#missing -eq $#settled && ! /etc/group -nt $REPLY.fpath ]] || return
    fi
  fi
  [[ ${(%)clock} == $now ]] || return
  _dot_zsh_dump_began=($mode "$2")
}

_dot_zsh_dump_stamp() {
  local code=$?
  emulate -L zsh
  setopt extendedglob
  local dir
  local -a began dirs links loose files line counts
  began=("${(@)_dot_zsh_dump_began}")
  unset _dot_zsh_dump_began
  (( code == 0 && $#began == 8 && ! $+_comp_secure )) || return code
  [[ $_comp_dumpfile == $began[3] && -f $began[3] && -w ${began[3]:h} ]] || return code
  files=("${(@M)fpath:#(|[^/]*|*[]$'\n'\\*?[()<>|#^~]*)}")
  (( ! $#files )) || return code
  [[ -n ${functions_source[compinit]-} && ${functions_source[compinit]:h} == ${functions_source[compaudit]:h} ]] || return code
  _dot_zsh_audit_replays $began[2] $began[5] $began[6] "$began[7]" "$began[8]" || return code
  dirs=($^fpath(N-/))
  for dir in $dirs; do
    files=($dir/^([^_]*|*~|*.zwc)(N))
    counts+=($#files)
    [[ $dir:A == $dir ]] || links+=($dir $dir:A)
  done
  IFS=$' \t' read -rA line < $began[3]
  [[ $line[2] == $(( ${(j:+:)counts:-0} )) && $line[4] == $ZSH_VERSION ]] || return code
  if [[ $began[2] != use ]]; then
    loose=($fpath ${(u)fpath:h})
    loose=($^loose(N-f:g+w:,-f:o+w:,-^u0u$EUID))
  fi
  print -r -- "$began[1]"$'\n'"$ZSH_VERSION $began[2] $UID $EUID $EGID ${LOGNAME-}"$'\n'"${(q)began[4]} ${(q)began[8]}"$'\n'"${(F)fpath}"$'\n\n'"${(F)${(@)fpath:|dirs}}"$'\n\n'"${(F)links}"$'\n\n'"${(F)loose}"$'\n\n'"${(F)counts}"$'\n\n'end 2>/dev/null >| $began[3].fpath
  return code
}

_dot_zsh_audit_replays() {
  emulate -L zsh
  local want=$3$4 found=$5
  [[ -n $found ]] || found=${${commands[getent]:+1}:-0}
  if (( ! found )); then
    _dot_zsh_getent _dot_zsh_getent_text
    want=1$functions[_dot_zsh_getent_text]
    unfunction _dot_zsh_getent_text
  fi
  [[ $+functions[getent]${functions[getent]-} == $want ]] || return 1
  if [[ $1 != use && ( -e /proc/$$/exe || -e /proc/$$/object/a.out ) ]]; then
    (( $+builtins[zstat] ))
  else
    [[ $+builtins[zstat] == $2 ]]
  fi
}

_dot_zsh_audited() {
  emulate -L zsh
  local mode=${_dot_zsh_dump_began[1]-} found=${_dot_zsh_dump_began[2]-}
  unset _dot_zsh_dump_began
  [[ -n $found ]] || found=${${commands[getent]:+1}:-0}
  (( found )) || _dot_zsh_getent getent
  [[ $mode == use || ! ( -e /proc/$$/exe || -e /proc/$$/object/a.out ) ]] || zmodload -F zsh/stat b:zstat 2>/dev/null
  return 0
}

_dot_zsh_getent() {
  emulate -L zsh -o no_aliases
  eval "$1"'() {
  if [[ $1 = hosts ]]; then
    sed '\''s/#.*//'\'' /etc/$1 | grep -w $2
  elif [[ $2 = <-> ]]; then
    grep ":$2:[^:]*$" /etc/$1
  else
    grep "^$2:" /etc/$1
  fi
}'
}
