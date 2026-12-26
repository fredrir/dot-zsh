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
  local follows=
  [[ -o zle && ! -v ZSH_EXECUTION_STRING && ! -v ZSH_SCRIPT ]] && follows=1
  emulate -L zsh
  setopt extendedglob
  local clock='%D{%s}' REPLY mode text head from to dir table=${2:+$PATH}
  local -a parts missing dirs settled loose files line
  local -A counted
  local -i now=${(%)clock} age
  unset _dot_zsh_dump_began
  [[ ${functions[compinit]-} == 'builtin autoload -X'* ]] || return
  [[ ${functions[compaudit]-builtin autoload -X} == 'builtin autoload -X'* ]] || return
  _dot_zsh_dump "${@:3}" || return
  typeset -ga _dot_zsh_dump_began
  if [[ -w $REPLY:h && ( -z ${_dot_zsh_dump_root-} || $REPLY == "$_dot_zsh_dump_root"/* ) ]]; then
    _dot_zsh_dump_began=($now $mode "$REPLY" "$1" "$2" "$table" $now-$$ "$follows")
  fi
  [[ -f $REPLY && -r $REPLY.fpath ]] || return
  text=$(<$REPLY.fpath)
  parts=("${(@ps:\n\n:)text}")
  head=$parts[1]
  [[ $#parts -eq 9 && $parts[9] == end && $parts[7] == <->-<-> && ${head%%$'\n'*} == <-> ]] || return
  [[ ${head#*$'\n'} == "$ZSH_VERSION $mode $UID $EUID $EGID ${LOGNAME-} ${(q)HOST}"$'\n'"${(q)1} ${(q)2} ${(q)table}"$'\n'"${(F)fpath}" ]] || return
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
  _dot_zsh_dump_began=("$REPLY" "$parts[8]")
}

_dot_zsh_dump_stamp() {
  local code=$?
  emulate -L zsh
  setopt localtraps
  trap '' PIPE
  if (( $#_dot_zsh_dump_began == 8 )); then
    (( code || $+_comp_secure )) || : >| $_dot_zsh_dump_began[3].fpath.$_dot_zsh_dump_began[7].go
    print -u9
  fi 2>/dev/null
  unset _dot_zsh_dump_began
  return code
}

_dot_zsh_dump_go() {
  emulate -L zsh
  local REPLY
  (( $#_dot_zsh_dump_began == 8 )) || return
  read -r -t 10
  [[ -e $_dot_zsh_dump_began[3].fpath.$_dot_zsh_dump_began[7].go ]]
}

_dot_zsh_dump_follows() {
  emulate -L zsh
  [[ -n $_dot_zsh_dump_began[8] ]]
}

_dot_zsh_dump_state() {
  local -A _dot_zsh_dump_set
  if (( ${+_dot_zsh_dump_options} )); then
    _dot_zsh_dump_set=("${(@kv)_dot_zsh_dump_options}")
  else
    _dot_zsh_dump_set=("${(@kv)options}")
  fi
  emulate -L zsh
  setopt extendedglob
  local MATCH MBEGIN MEND _dot_zsh_dump_name _dot_zsh_dump_type _dot_zsh_dump_at=$'\1'
  local -a _dot_zsh_dump_list _dot_zsh_dump_all
  local -A _dot_zsh_dump_hash
  local -a _dot_zsh_dump_skip=('*' @ '#' '?' '$' ! - _ 0 argv ARGC status pipestatus LINENO PPID
    RANDOM SECONDS ERRNO HISTCMD TTYIDLE COLUMNS LINES ZSH_EVAL_CONTEXT zsh_eval_context
    ZSH_SUBSHELL OPTIND OPTARG TRY_BLOCK_ERROR TRY_BLOCK_INTERRUPT MATCH MBEGIN MEND)
  print -rn -- status$'\1\1'$1$'\0'modules$'\1\1'
  zmodload -L
  print -rn -- $'\0'listed$'\1\1'
  functions
  print -rn -- $'\0'math$'\1\1'
  functions -M
  print -rn -- $'\0'traps$'\1\1'
  trap
  print -rn -- $'\0'zstyles$'\1\1'
  zstyle -L
  for _dot_zsh_dump_name in $keymaps; do
    print -rn -- $'\0'bindkey$'\1'$_dot_zsh_dump_name$'\1'
    bindkey -LM $_dot_zsh_dump_name
  done
  print -rn -- $'\0'
  [[ -z $_dot_zsh_dump_began[5] ]] || print -rn -- hash$'\1\1'${(F)${(of)"$(hash)"}}$'\0'
  for _dot_zsh_dump_name in ${(k)modules[(R)loaded]}; do
    zmodload -FlP _dot_zsh_dump_list $_dot_zsh_dump_name 2>/dev/null || _dot_zsh_dump_list=()
    _dot_zsh_dump_all+=(module$'\1'$_dot_zsh_dump_name$'\1'"${(o)_dot_zsh_dump_list}")
  done
  for _dot_zsh_dump_name in reswords dis_reswords patchars dis_patchars keymaps; do
    _dot_zsh_dump_list=("${(@Po)_dot_zsh_dump_name}")
    _dot_zsh_dump_all+=($_dot_zsh_dump_name$'\1\1'"${(q)_dot_zsh_dump_list}")
  done
  for _dot_zsh_dump_name in options aliases galiases saliases dis_aliases dis_galiases dis_saliases \
    dis_functions builtins dis_builtins nameddirs widgets; do
    case $_dot_zsh_dump_name in
      options) _dot_zsh_dump_hash=("${(@kv)_dot_zsh_dump_set}") ;;
      *) _dot_zsh_dump_hash=("${(@Pkv)_dot_zsh_dump_name}") ;;
    esac
    _dot_zsh_dump_all+=(${(@)${(@k)_dot_zsh_dump_hash}/(#m)*/$_dot_zsh_dump_name$_dot_zsh_dump_at$MATCH$_dot_zsh_dump_at$_dot_zsh_dump_hash[$MATCH]})
  done
  _dot_zsh_dump_all+=(${(@)${(@k)functions}/(#m)*/function$_dot_zsh_dump_at$MATCH$_dot_zsh_dump_at$functions[$MATCH]})
  for _dot_zsh_dump_name in ${(k)parameters}; do
    _dot_zsh_dump_type=$parameters[$_dot_zsh_dump_name]
    case $_dot_zsh_dump_name:$_dot_zsh_dump_type in
      _dot_zsh_dump_*|*:*local*|*:*hideval*special*) continue ;;
    esac
    (( ! ${_dot_zsh_dump_skip[(Ie)$_dot_zsh_dump_name]} )) || continue
    _dot_zsh_dump_all+=(type$'\1'$_dot_zsh_dump_name$'\1'$_dot_zsh_dump_type)
    case $_dot_zsh_dump_type in
      association*)
        _dot_zsh_dump_hash=("${(@Pkv)_dot_zsh_dump_name}")
        _dot_zsh_dump_all+=(${(@)${(@k)_dot_zsh_dump_hash}/(#m)*/entry$_dot_zsh_dump_at$_dot_zsh_dump_name$_dot_zsh_dump_at$MATCH$_dot_zsh_dump_at$_dot_zsh_dump_hash[$MATCH]})
        ;;
      array*)
        _dot_zsh_dump_list=("${(@P)_dot_zsh_dump_name}")
        _dot_zsh_dump_list=("${(@q)_dot_zsh_dump_list}")
        _dot_zsh_dump_all+=(value$'\1'$_dot_zsh_dump_name$'\1'"$_dot_zsh_dump_list")
        ;;
      *) _dot_zsh_dump_all+=(value$'\1'$_dot_zsh_dump_name$'\1'"${(qP)_dot_zsh_dump_name}") ;;
    esac
  done
  print -rN -- $_dot_zsh_dump_all
}

_dot_zsh_dump_left() {
  emulate -L zsh
  setopt extendedglob
  local at=$'\1' element kind name value type flags attribute
  local -a full loaded missing extra records names words attributes
  full=("${(@ps:\0:)1}")
  loaded=("${(@ps:\0:)2}")
  [[ $full[1] == status$'\1\1'0 && $loaded[1] == status$'\1\1'0 ]] || return 1
  missing=(${full:|loaded})
  extra=(${loaded:|full})
  for element in $extra; do
    kind=${element%%$'\1'*} name=${${element#*$'\1'}%%$'\1'*}
    [[ $kind == entry ]] && kind=type
    (( ${full[(I)$kind$at${(b)name}$at*]} )) || return 1
  done
  for element in $missing; do
    kind=${element%%$'\1'*} name=${${element#*$'\1'}%%$'\1'*} value=${element#*$'\1'*$'\1'}
    case $kind in
      function)
        if [[ $value != 'builtin autoload -X'* ]]; then
          records+=("f ${(q)name} ${(q)value}")
        elif [[ $'\n'${full[(r)listed$at*]#*$'\1\1'} == *$'\n'"${(q-)name} () {"$'\n\t# undefined\n\tbuiltin autoload -X'([[:alpha:]]#)$'\n}\n'* ]]; then
          value=${${(M)value%-X*}#-X}
          [[ $'\n'${full[(r)listed$at*]#*$'\1\1'} == *$'\n'"${(q-)name} () {"$'\n\t# undefined\n\tbuiltin autoload -X'${value}z$'\n}\n'* ]] && value+=z
          records+=("u ${(q)name} ${(q)value}")
        else
          return 1
        fi
        ;;
      module) records+=("m ${(q)name} $value") ;;
      hash) records+=(h) ;;
      type|value|entry) names+=($name) ;;
    esac
  done
  for name in ${(u)names}; do
    [[ $name != _comp_secure ]] || return 1
    type=${${full[(r)type$at${(b)name}$at*]}#*$'\1'*$'\1'}
    value=${${loaded[(r)type$at${(b)name}$at*]}#*$'\1'*$'\1'}
    [[ -n $type && ( -z $value || ${value%%-*} == "${type%%-*}" ) ]] || return 1
    flags=
    attributes=(${(s:-:)type})
    for attribute in ${attributes[2,-1]}; do
      case $attribute in
        export) flags+=x ;;
        unique) flags+=U ;;
        hideval) flags+=H ;;
        hide) flags+=h ;;
        tag) flags+=t ;;
        *) return 1 ;;
      esac
    done
    case ${type%%-*} in
      scalar) value=${${full[(r)value$at${(b)name}$at*]}#*$'\1'*$'\1'} ;;
      integer) flags+=i value=${${full[(r)value$at${(b)name}$at*]}#*$'\1'*$'\1'} ;;
      array) flags+=a value=${${full[(r)value$at${(b)name}$at*]}#*$'\1'*$'\1'} ;;
      association)
        flags+=A
        words=()
        for element in ${(M)full:#entry$'\1'${(b)name}$'\1'*}; do
          element=${element#*$'\1'*$'\1'}
          words+=("${(q)element%%$'\1'*}" "${(q)element#*$'\1'}")
        done
        value="$words"
        ;;
      *) return 1 ;;
    esac
    records+=("p ${(q)name} ${(q)flags} $value")
  done
  print -r -- ${(F)records}
}

_dot_zsh_dump_same() {
  emulate -L zsh
  local -a full again missing extra
  full=("${(@ps:\0:)1}")
  again=("${(@ps:\0:)2}")
  missing=(${full:|again})
  extra=(${again:|full})
  (( ! $#missing && ! $#extra ))
}

_dot_zsh_dump_replay() {
  emulate -L zsh -o no_aliases
  local _dot_zsh_dump_line
  local -a _dot_zsh_dump_words
  for _dot_zsh_dump_line in ${(f)1}; do
    _dot_zsh_dump_words=("${(@Q)${(z)_dot_zsh_dump_line}}")
    case $_dot_zsh_dump_words[1] in
      f) functions[$_dot_zsh_dump_words[2]]=$_dot_zsh_dump_words[3] ;;
      u) autoload ${_dot_zsh_dump_words[3]:+-$_dot_zsh_dump_words[3]} -- $_dot_zsh_dump_words[2] ;;
      m) zmodload -F $_dot_zsh_dump_words[2] ${_dot_zsh_dump_words[3,-1]} ;;
      h) hash -f ;;
      p)
        case $_dot_zsh_dump_words[3] in
          *[aA])
            typeset -g$_dot_zsh_dump_words[3] -- $_dot_zsh_dump_words[2]
            set -A $_dot_zsh_dump_words[2] "${(@)_dot_zsh_dump_words[4,-1]}"
            ;;
          *) typeset -g$_dot_zsh_dump_words[3] -- $_dot_zsh_dump_words[2]=$_dot_zsh_dump_words[4] ;;
        esac
        ;;
    esac
  done
}

_dot_zsh_dump_settle() {
  local _dot_zsh_dump_done=$?
  local -A _dot_zsh_dump_options=("${(@kv)options}")
  emulate -L zsh
  local _dot_zsh_dump_left _dot_zsh_dump_name=$_dot_zsh_dump_began[3].fpath.$_dot_zsh_dump_began[7]
  {
    _dot_zsh_dump_left=$(_dot_zsh_dump_left "$_dot_zsh_dump_full" "$(_dot_zsh_dump_state $_dot_zsh_dump_done)") || return
    _dot_zsh_dump_replay "$_dot_zsh_dump_left"
    _dot_zsh_dump_same "$_dot_zsh_dump_full" "$(_dot_zsh_dump_state $_dot_zsh_dump_done)" || return
    _dot_zsh_dump_write "$_dot_zsh_dump_left"
  } always {
    _dot_zsh_dump_done=$?
    _dot_zsh_dump_end $_dot_zsh_dump_name $_dot_zsh_dump_done
  }
}

_dot_zsh_dump_link() (
  emulate -L zsh
  local code=$_dot_zsh_dump_began[3].fpath.$_dot_zsh_dump_began[7]
  zmodload -F zsh/files b:zf_ln b:zf_rm || exit
  zf_ln -- $_dot_zsh_dump_began[3] $code || { zf_rm -f -- $code.go; exit 1 }
)

_dot_zsh_dump_end() (
  emulate -L zsh
  zmodload -F zsh/files b:zf_rm || exit
  (( ! $2 )) || zf_rm -f -- $1
  zf_rm -f -- $1.go
)

_dot_zsh_dump_write() {
  emulate -L zsh
  setopt extendedglob
  local dir text
  local -a began dirs links loose files counts
  began=("${(@)_dot_zsh_dump_began}")
  [[ $_comp_dumpfile == "${began[3]}" && -f $began[3] ]] || return
  files=("${(@M)fpath:#(|[^/]*|*[]$'\n'\\*?[()<>|#^~]*)}")
  (( ! $#files )) || return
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
  text="$began[1]"$'\n'"$ZSH_VERSION $began[2] $UID $EUID $EGID ${LOGNAME-} ${(q)HOST}"$'\n'"${(q)began[4]} ${(q)began[5]} ${(q)began[6]}"$'\n'"${(F)fpath}"$'\n\n'"${(F)${(@)fpath:|dirs}}"$'\n\n'"${(F)links}"$'\n\n'"${(F)loose}"$'\n\n'"${(F)counts}"$'\n\n'"${(F)files}"$'\n\n'"$began[7]"$'\n\n'"$1"$'\n\n'end
  _dot_zsh_dump_bind $began[3] $began[7] $(( ${(j:+:)counts:-0} )) "$began[4]" "$text" || return
  [[ -n $began[4] || -e $began[3].zwc ]] || { _dot_zsh_dump_compile $began[3] $began[7] &! }
  return 0
}

_dot_zsh_dump_bind() (
  emulate -L zsh
  setopt extendedglob
  local code=$1.fpath.$2 line
  local -a old first lines
  zmodload -F zsh/files b:zf_rm || exit
  kill -0 ${2##*-} || exit
  [[ -e $code.go && $code -ef $1 && ! $code -nt $code.go ]] || exit
  IFS=$' \t' read -rA first < $code
  [[ $first[2] == "$3" && $first[4] == "$ZSH_VERSION" ]] || exit
  [[ -z $4 ]] || lines=("${(@f)$(<$code)}")
  for line in ${(f)4}; do
    (( ${lines[(Ie)$line]} )) || exit
  done
  print -r -- $5 >| $1.fpath || exit
  old=($1.fpath.<->-<->(|.zwc|.at|.new.zwc|.go)(N))
  old=(${old:#$code(|.go)})
  (( ! $#old )) || zf_rm -f -- $old
  exit 0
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

_dot_zsh_audited() {
  emulate -L zsh
  (( ! ${#_dot_zsh_dump_code} )) || _comp_dumpfile=$_dot_zsh_dump_began[1]
  _dot_zsh_dump_replay "$_dot_zsh_dump_began[2]"
  unset _dot_zsh_dump_began _dot_zsh_dump_code
  return 0
}
