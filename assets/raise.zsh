# `eval` of a statement: the error that stopped it, which `eval` cleared, stops what runs it
_dot_zsh_raise() {
  local code=$?
  if (( ${_dot_zsh_stopped:-0} )); then
    unset _dot_zsh_stopped
    { : $(( 1 / 0 )) } 2>/dev/null
  fi
  unset _dot_zsh_stopped
  return code
}
