_dot_zsh_drain() {
  local -i _dot_zsh_code=$? _dot_zsh_at _dot_zsh_ran _dot_zsh_run
  local _dot_zsh_entry
  if (( ${+_dot_zsh_defer_queue} )); then
    () {
      local -i _dot_zsh_defer_at
      _dot_zsh_at=1 _dot_zsh_ran=0
      while (( _dot_zsh_at <= ${#_dot_zsh_defer_queue} )); do
        _dot_zsh_entry=${_dot_zsh_defer_queue[_dot_zsh_at]} _dot_zsh_run=0
        if [[ $_dot_zsh_entry == ': __dz_defer;'* ]]; then
          _dot_zsh_run=${@[(Ie)+]}
        elif [[ $_dot_zsh_entry == __dz_defer_<->\;* ]]; then
          _dot_zsh_run=${@[(Ie)${${_dot_zsh_entry%%;*}#__dz_defer_}]}
        fi
        if (( _dot_zsh_run )); then
          _dot_zsh_defer_at=_dot_zsh_at+1 _dot_zsh_ran=1
          () { eval "$1" } "$_dot_zsh_entry" || :
          _dot_zsh_defer_queue[_dot_zsh_at]=()
        else
          (( _dot_zsh_at++ ))
        fi
      done
      if (( _dot_zsh_ran && ! ${#_dot_zsh_defer_queue} )); then
        _dot_zsh_defer_queue=(:)
      fi
    } "$@"
  fi
  if (( ${+_defer_queue} )); then
    () {
      local -i _defer_at
      _dot_zsh_at=1 _dot_zsh_ran=0
      while (( _dot_zsh_at <= ${#_defer_queue} )); do
        _dot_zsh_entry=${_defer_queue[_dot_zsh_at]} _dot_zsh_run=0
        if [[ $_dot_zsh_entry == ': __dz_defer;'* ]]; then
          _dot_zsh_run=${@[(Ie)+]}
        elif [[ $_dot_zsh_entry == __dz_defer_<->\;* ]]; then
          _dot_zsh_run=${@[(Ie)${${_dot_zsh_entry%%;*}#__dz_defer_}]}
        fi
        if (( _dot_zsh_run )); then
          _defer_at=_dot_zsh_at+1 _dot_zsh_ran=1
          () { eval "$1" } "$_dot_zsh_entry" || :
          _defer_queue[_dot_zsh_at]=()
        else
          (( _dot_zsh_at++ ))
        fi
      done
      if (( _dot_zsh_ran && ! ${#_defer_queue} )); then
        _defer_queue=(:)
      fi
    } "$@"
  fi
  return _dot_zsh_code
}
