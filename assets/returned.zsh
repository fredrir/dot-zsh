_dot_zsh_returned() {
  local code=$?
  (( ${+_dot_zsh_return} )) && code=$_dot_zsh_return
  unset _dot_zsh_return
  return code
}
