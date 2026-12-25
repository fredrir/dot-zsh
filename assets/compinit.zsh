_dot_zsh_dump() {
  REPLY='' mode=ask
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
  [[ -f $REPLY && -r $REPLY.fpath ]] || return
  text=$(<$REPLY.fpath)
  parts=("${(@ps:\n\n:)text}")
  head=$parts[1]
  [[ $#parts -eq 8 && $parts[8] == end && $parts[7] == <->-<-> && ${head%%$'\n'*} == <-> ]] || return
  [[ ${head#*$'\n'} == "$ZSH_VERSION $mode $UID $EUID $EGID ${LOGNAME-} ${(q)HOST}"$'\n'"${(q)1} ${(q)2}"$'\n'"${(F)fpath}" ]] || return
  (( (age = now - ${head%%$'\n'*} + 1) > 0 )) || return
  dir=$REPLY.fpath.$parts[7]
  if [[ $dir -ef $REPLY ]]; then
    [[ ! $REPLY -nt $REPLY.fpath ]] || return
  else
    [[ -f $dir && "$(<$REPLY)" == "$(<$dir)" ]] || return
  fi
  missing=(${(f)parts[2]})
  missing=($^missing(N-/))
  (( ! $#missing )) || return
  missing=(${(f)parts[2]})
  dirs=(${fpath:|missing})
  line=(${(f)parts[5]})
  IFS=$' \t' read -rA files < $REPLY
  [[ $#line -eq $#dirs && -z ${line:#<->} ]] || return
  [[ $files[2] == $(( ${(j:+:)line:-0} )) && $files[4] == "$ZSH_VERSION" ]] || return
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
  files=($^fpath(N@))
  [[ "${(F)files}" == "$parts[6]" ]] || return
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
  (( ${(%)clock} - now <= 1 )) || return
  typeset -ga _dot_zsh_dump_code
  _dot_zsh_dump_code=()
  dir=$REPLY.fpath.$parts[7]
  if [[ ! -e $REPLY.zwc && $dir -ot $dir.zwc ]]; then
    files=(${(Mk)galiases:#(_*|[-+]*|(.|)[a-z][a-z-]#|zsh/complist)} ${(Mk)aliases:#(zle|bindkey|autoload|typeset|zmodload)})
    (( $#files )) || _dot_zsh_dump_code=(-d $dir)
  fi
  _dot_zsh_dump_began=($mode "$2" "$REPLY")
}

_dot_zsh_dump_stamp() {
  local code=$?
  emulate -L zsh
  setopt extendedglob
  local dir id text
  local -a began dirs links loose files counts
  began=("${(@)_dot_zsh_dump_began}")
  unset _dot_zsh_dump_began
  (( code == 0 && $#began == 8 && ! $+_comp_secure )) || return code
  [[ $_comp_dumpfile == "${began[3]}" && -f $began[3] && -w ${began[3]:h} ]] || return code
  [[ -z ${_dot_zsh_dump_root-} || $began[3] == "$_dot_zsh_dump_root"/* ]] || return code
  files=("${(@M)fpath:#(|[^/]*|*[]$'\n'\\*?[()<>|#^~]*)}")
  (( ! $#files )) || return code
  [[ -n ${functions_source[compinit]-} && ${functions_source[compinit]:h} == "${functions_source[compaudit]:h}" ]] || return code
  _dot_zsh_audit_replays $began[2] $began[5] $began[6] "$began[7]" "$began[8]" || return code
  dirs=($^fpath(N-/))
  for dir in $dirs; do
    files=($dir/^([^_]*|*~|*.zwc)(N))
    counts+=($#files)
    [[ $dir:A == "$dir" ]] || links+=($dir $dir:A)
  done
  if [[ $began[2] != use ]]; then
    loose=($fpath ${(u)fpath:h})
    loose=($^loose(N-f:g+w:,-f:o+w:,-^u0u$EUID))
  fi
  files=($^fpath(N@))
  id=$began[1]-$$
  text="$began[1]"$'\n'"$ZSH_VERSION $began[2] $UID $EUID $EGID ${LOGNAME-} ${(q)HOST}"$'\n'"${(q)began[4]} ${(q)began[8]}"$'\n'"${(F)fpath}"$'\n\n'"${(F)${(@)fpath:|dirs}}"$'\n\n'"${(F)links}"$'\n\n'"${(F)loose}"$'\n\n'"${(F)counts}"$'\n\n'"${(F)files}"$'\n\n'"$id"$'\n\n'end
  _dot_zsh_dump_bind $began[3] $id $(( ${(j:+:)counts:-0} )) "$began[4]" "$text" 2>/dev/null || return code
  [[ -n $began[4] || -e $began[3].zwc ]] || { _dot_zsh_dump_compile $began[3] $id &! } >/dev/null 2>&1
  return code
}

_dot_zsh_dump_bind() (
  emulate -L zsh
  setopt extendedglob
  local code=$1.fpath.$2 line
  local -a old first lines
  zmodload -F zsh/files b:zf_ln b:zf_rm || exit
  old=($1.fpath.<->-<->(|.zwc|.at|.new.zwc)(N))
  (( ! $#old )) || zf_rm -f -- $old
  zf_ln -- $1 $code || exit
  IFS=$' \t' read -rA first < $code
  if [[ $first[2] == "$3" && $first[4] == "$ZSH_VERSION" ]]; then
    [[ -z $4 ]] || lines=("${(@f)$(<$code)}")
    for line in ${(f)4}; do
      (( ${lines[(Ie)$line]} )) || break
      line=
    done
    [[ -n $line ]] || { print -r -- $5 >| $1.fpath && exit 0 }
  fi
  zf_rm -f -- $code
  exit 1
)

_dot_zsh_dump_compile() {
  emulate -L zsh
  setopt extendedglob
  local code=$1.fpath.$2 text word last=';'
  local -a words
  zmodload -F zsh/files b:zf_mv b:zf_rm || return
  {
    : >| $code.at
    [[ $code -ot $code.at ]] || return
    text=$(<$code)
    words=("${(@Z:C:)text}")
    for word in $words; do
      [[ $last != ';' || $word == (\;|\)|[_a-z]##=\(|\'*\'|zle|bindkey|autoload|typeset|zmodload) ]] || return
      last=$word
    done
    words=(${words:#(\;|\)|[_a-z]##=\(|\'*\')})
    [[ -z ${words:#(_*|[-+]*|(.|)[a-z][a-z-]#|zsh/complist)} ]] || return
    zcompile -U $code.new.zwc $code || return
    command sync $code.new.zwc
    [[ $code -ot $code.at ]] || return
    zf_mv -f -- $code.new.zwc $code.zwc
  } always {
    zf_rm -f -- $code.at $code.new.zwc
  }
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
  [[ $+functions[getent]${functions[getent]-} == "$want" ]] || return 1
  if [[ $1 != use && ( -e /proc/$$/exe || -e /proc/$$/object/a.out ) ]]; then
    (( $+builtins[zstat] ))
  else
    [[ $+builtins[zstat] == "$2" ]]
  fi
}

_dot_zsh_audited() {
  emulate -L zsh
  local mode=${_dot_zsh_dump_began[1]-} found=${_dot_zsh_dump_began[2]-}
  (( ! ${#_dot_zsh_dump_code} )) || _comp_dumpfile=$_dot_zsh_dump_began[3]
  unset _dot_zsh_dump_began _dot_zsh_dump_code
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
