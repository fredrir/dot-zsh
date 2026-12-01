# `source` of a file: 126 when an error stopped it, else its status
_dot_zsh_status() {
  local code=$?
  (( ${_dot_zsh_stopped:-0} )) && code=126
  unset _dot_zsh_stopped
  return code
}
