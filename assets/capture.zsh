# Sourced after ~/.zshrc by dot-zsh, aliases off: wraps zsh-autosuggestions' first binding,
# dumps what it changed as NUL-separated table, name, value records, then kills the shell.
HISTFILE=@HISTFILE@

__dzc_record() {
  builtin print -rn -- "$1"$'\0'"${2//$'\0'/\\0}"$'\0'"${3//$'\0'/\\0}"$'\0'
}

# Global parameters by name, as type and value, into the association named $1
__dzc_snapshot() {
  local __dzc_name __dzc_type __dzc_value
  local -A __dzc_table
  for __dzc_name in ${(k)parameters}; do
    __dzc_type=${parameters[$__dzc_name]}
    [[ $__dzc_type == *(local|special|hideval)* ]] && continue
    if [[ $__dzc_type == association* ]]; then
      __dzc_table=("${(@Pkv)__dzc_name}")
      __dzc_value=${(j:\0:)${(@okv)__dzc_table}}
    else
      __dzc_value=${(Pj:\0:)__dzc_name}
    fi
    builtin eval "$1[\$__dzc_name]=\$__dzc_type=\$__dzc_value"
  done
}

__dzc_capture() {
  local REPLY __dzc_name
  _dot_zsh_autosuggest_key
  local __dzc_key=$REPLY
  local -A __dzc_functions=("${(@kv)functions}") __dzc_widgets=("${(@kv)widgets}")
  local -A __dzc_before __dzc_after
  # Reading a parameter can load the module behind it; the second pass sees it loaded
  __dzc_snapshot __dzc_before
  __dzc_before=()
  __dzc_snapshot __dzc_before
  __dzc_original "$@"
  __dzc_snapshot __dzc_after
  {
    __dzc_record key '' $__dzc_key
    for __dzc_name in ${(ok)functions}; do
      (( ${+__dzc_functions[$__dzc_name]} )) &&
        [[ $__dzc_functions[$__dzc_name] == "$functions[$__dzc_name]" ]] && continue
      __dzc_record functions $__dzc_name $functions[$__dzc_name]
    done
    for __dzc_name in ${(ok)__dzc_functions}; do
      (( $+functions[$__dzc_name] )) || __dzc_record removed function $__dzc_name
    done
    for __dzc_name in ${(ok)widgets}; do
      (( ${+__dzc_widgets[$__dzc_name]} )) &&
        [[ $__dzc_widgets[$__dzc_name] == "$widgets[$__dzc_name]" ]] && continue
      __dzc_record widgets $__dzc_name $widgets[$__dzc_name]
    done
    for __dzc_name in ${(ok)__dzc_widgets}; do
      (( $+widgets[$__dzc_name] )) || __dzc_record removed widget $__dzc_name
    done
    for __dzc_name in ${(ok)__dzc_after}; do
      (( ${+__dzc_before[$__dzc_name]} )) &&
        [[ $__dzc_before[$__dzc_name] == "$__dzc_after[$__dzc_name]" ]] && continue
      __dzc_record parameters $__dzc_name $parameters[$__dzc_name]
    done
    for __dzc_name in ${(ok)__dzc_before}; do
      (( ${+__dzc_after[$__dzc_name]} )) || __dzc_record removed parameter $__dzc_name
    done
    for __dzc_name in ${(ok)_ZSH_AUTOSUGGEST_BIND_COUNTS}; do
      __dzc_record counts $__dzc_name $_ZSH_AUTOSUGGEST_BIND_COUNTS[$__dzc_name]
    done
    __dzc_record end '' ''
  } >| @DUMP@
  builtin kill -KILL $$
}

__dzc_install() {
  (( $+functions[_zsh_autosuggest_bind_widgets] )) || return
  builtin functions -c _zsh_autosuggest_bind_widgets __dzc_original
  _zsh_autosuggest_bind_widgets() { __dzc_capture "$@" }
}

if (( $+functions[_zsh_autosuggest_bind_widgets] )); then
  __dzc_install
elif (( $+functions[defer] )); then
  defer __dzc_install
fi

# Once the queue is empty without the binding having run
__dzc_ready() {
  (( $#_defer_queue )) && return
  builtin zle -F $1
  { __dzc_record unbound '' ''; __dzc_record end '' '' } >| @DUMP@
  builtin kill -KILL $$
}

typeset -g __dzc_fd
builtin exec {__dzc_fd}</dev/null
builtin zle -F $__dzc_fd __dzc_ready
