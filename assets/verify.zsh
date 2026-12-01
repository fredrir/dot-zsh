# Sourced after ~/.zshrc by `dot-zsh verify`, aliases off: dumps the state as NUL-separated
# table, name, value records once the deferred queue is empty, then kills the shell.
typeset -g __dzv_histfile=$HISTFILE __dzv_scratch_histfile=@HISTFILE@
HISTFILE=$__dzv_scratch_histfile

__dzv_record() {
  builtin print -rn -- "$1"$'\0'"${2//$'\0'/\\0}"$'\0'"${3//$'\0'/\\0}"$'\0'
}

__dzv_dump() {
  builtin emulate -L zsh -o extended_glob
  # Prefixed, so no local hides a global
  local __dzv_name __dzv_value __dzv_line __dzv_keymap __dzv_flag __dzv_dir __dzv_file
  local -a __dzv_words
  local -A __dzv_hash
  # Values of this call or this session, not of what startup set
  local -a __dzv_skip=('*' @ '#' '?' '$' ! - _ 0 argv ARGC status pipestatus LINENO PPID
    RANDOM SECONDS HISTCMD TTY TTYIDLE COLUMNS LINES ZSH_EVAL_CONTEXT zsh_eval_context
    ZSH_SUBSHELL OPTIND OPTARG TRY_BLOCK_ERROR TRY_BLOCK_INTERRUPT)
  # Completion scripts the bundle leaves to compinit, loaded as `autoload -U` loads them
  for __dzv_dir in @COMPLETIONS@; do
    (( ${fpath[(Ie)$__dzv_dir]} )) || continue
    for __dzv_file in "$__dzv_dir"/*(N.); do
      () { builtin emulate -L zsh -o no_aliases; builtin source $__dzv_file }
    done
  done
  {
    for __dzv_name __dzv_value in "${(@kv)__dzv_options}"; do
      __dzv_record options $__dzv_name $__dzv_value
    done
    for __dzv_name __dzv_value in "${(@kv)aliases}"; do
      __dzv_record aliases $__dzv_name $__dzv_value
    done
    for __dzv_name __dzv_value in "${(@kv)galiases}"; do
      __dzv_record global-aliases $__dzv_name $__dzv_value
    done
    for __dzv_name __dzv_value in "${(@kv)saliases}"; do
      __dzv_record suffix-aliases $__dzv_name $__dzv_value
    done
    for __dzv_name __dzv_value in "${(@kv)functions}"; do
      __dzv_record functions $__dzv_name $__dzv_value
    done
    for __dzv_name __dzv_value in "${(@kv)widgets}"; do
      __dzv_record widgets $__dzv_name $__dzv_value
    done
    for __dzv_name __dzv_value in "${(@kv)nameddirs}"; do
      __dzv_record named-dirs $__dzv_name $__dzv_value
    done
    for __dzv_name __dzv_value in "${(@kv)modules}"; do
      __dzv_record modules $__dzv_name $__dzv_value
    done
    for __dzv_name in ${(k)dis_builtins} ${(k)dis_reswords} ${(k)dis_aliases} \
      ${(k)dis_galiases} ${(k)dis_saliases} ${(k)dis_functions} $dis_patchars; do
      __dzv_record disabled $__dzv_name disabled
    done
    for __dzv_line in ${(f)"$(builtin functions -M)"}; do
      __dzv_record math-functions ${${(z)__dzv_line}[3]} $__dzv_line
    done
    for __dzv_line in ${(f)"$(builtin trap)"}; do
      __dzv_record traps ${${(z)__dzv_line}[-1]} $__dzv_line
    done
    for __dzv_line in ${(f)"$(builtin bindkey -lL)"}; do
      __dzv_record keymaps $__dzv_line $__dzv_line
    done
    for __dzv_keymap in $keymaps; do
      for __dzv_line in ${(f)"$(builtin bindkey -LM $__dzv_keymap)"}; do
        __dzv_words=(${(z)__dzv_line})
        __dzv_record bindings "$__dzv_keymap ${__dzv_words[1,-2]}" $__dzv_words[-1]
      done
    done
    for __dzv_line in ${(f)"$(builtin zstyle -L)"}; do
      __dzv_words=(${(z)__dzv_line})
      __dzv_flag=
      [[ $__dzv_words[2] == -e ]] && __dzv_flag='-e ' && shift __dzv_words
      __dzv_record zstyles "$__dzv_flag${(Q)__dzv_words[2]} ${(Q)__dzv_words[3]}" \
        "${(F)${(@Q)__dzv_words[4,-1]}}"
    done
    for __dzv_name in ${(k)parameters}; do
      [[ ${parameters[$__dzv_name]} == *(local|hideval)* ]] && continue
      (( ${__dzv_skip[(Ie)$__dzv_name]} )) && continue
      __dzv_record types $__dzv_name ${parameters[$__dzv_name]}
      case ${parameters[$__dzv_name]} in
        association*)
          __dzv_hash=("${(@Pkv)__dzv_name}")
          __dzv_value=
          for __dzv_line in ${(ko)__dzv_hash}; do
            __dzv_value+="$__dzv_line=$__dzv_hash[$__dzv_line]"$'\n'
          done
          ;;
        array*) __dzv_value=${(PF)__dzv_name} ;;
        *) __dzv_value=${(P)__dzv_name} ;;
      esac
      [[ $__dzv_name == HISTFILE && $HISTFILE == $__dzv_scratch_histfile ]] &&
        __dzv_value=$__dzv_histfile
      __dzv_record parameters $__dzv_name $__dzv_value
    done
    __dzv_record end '' ''
  } >| @DUMP@
}

__dzv_ready() {
  # Read before emulate, which changes them for the call
  local -A __dzv_options=("${(@kv)options}")
  builtin emulate -L zsh
  (( $#_defer_queue )) && return
  builtin zle -F $1
  __dzv_dump
  builtin kill -KILL $$
}

typeset -g __dzv_fd
builtin exec {__dzv_fd}</dev/null
builtin zle -F $__dzv_fd __dzv_ready
