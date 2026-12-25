_dot_zsh_drain() {
  local -i _dot_zsh_code=$? _dot_zsh_at _dot_zsh_ran
  if (( ${+_dot_zsh_defer_queue} )); then
    () {
      local -i _dot_zsh_defer_at
      _dot_zsh_at=1 _dot_zsh_ran=0
      while (( _dot_zsh_at <= ${#_dot_zsh_defer_queue} )); do
        if [[ ${_dot_zsh_defer_queue[_dot_zsh_at]} == __dz_defer_* || ${_dot_zsh_defer_queue[_dot_zsh_at]} == ': __dz_defer;'* ]]; then
          _dot_zsh_defer_at=_dot_zsh_at+1 _dot_zsh_ran=1
          () { eval "$1" } "${_dot_zsh_defer_queue[_dot_zsh_at]}" || :
          _dot_zsh_defer_queue[_dot_zsh_at]=()
        else
          (( _dot_zsh_at++ ))
        fi
      done
      if (( _dot_zsh_ran && ! ${#_dot_zsh_defer_queue} )); then
        _dot_zsh_defer_queue=(:)
      fi
    }
  fi
  if (( ${+_defer_queue} )); then
    () {
      local -i _defer_at
      _dot_zsh_at=1 _dot_zsh_ran=0
      while (( _dot_zsh_at <= ${#_defer_queue} )); do
        if [[ ${_defer_queue[_dot_zsh_at]} == __dz_defer_* || ${_defer_queue[_dot_zsh_at]} == ': __dz_defer;'* ]]; then
          _defer_at=_dot_zsh_at+1 _dot_zsh_ran=1
          () { eval "$1" } "${_defer_queue[_dot_zsh_at]}" || :
          _defer_queue[_dot_zsh_at]=()
        else
          (( _dot_zsh_at++ ))
        fi
      done
      if (( _dot_zsh_ran && ! ${#_defer_queue} )); then
        _defer_queue=(:)
      fi
    }
  fi
  return _dot_zsh_code
}
