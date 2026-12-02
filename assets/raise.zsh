_dot_zsh_raise() {
  local code=$?
  if (( ${_dot_zsh_stopped:-0} )); then
    unset _dot_zsh_stopped
    { : $(( 1 / 0 )) } 2>/dev/null
  fi
  unset _dot_zsh_stopped
  return code
}
