zmodload zsh/parameter 2>/dev/null

_dot_zsh_whence() {
  local arg out line name flags=''
  local -i bundled code
  for arg in "$@"; do
    if [[ $arg == -[[:alpha:]]* ]]; then
      flags+=${arg#-}
    elif [[ ${functions_source[$arg]-} == "@BUNDLE@" ]]; then
      bundled=1
    fi
  done
  if (( ! bundled )) || [[ $flags != *v* || $flags == *[cfw]* ]]; then
    builtin whence "$@"
    return
  fi
  out=$(builtin whence "$@")
  code=$?
  if (( ! ${+_dot_zsh_origins} )); then
    typeset -gA _dot_zsh_origins
    [[ -r @ORIGINS@ ]] && for line in "${(@f)$(<@ORIGINS@)}"; do
      _dot_zsh_origins[${line%%$'\t'*}]=${line#*$'\t'}
    done
  fi
  for line in "${(@f)out}"; do
    name=${line% is a shell function from "@BUNDLE@"}
    if [[ $name != "$line" && -n ${_dot_zsh_origins[$name]-} ]]; then
      line="$name is a shell function from ${_dot_zsh_origins[$name]}"
    fi
    print -r -- "$line"
  done
  return $code
}

# A copy of these without the helper, as in a shell snapshot, runs the builtins
whence() {
  (( $+functions[_dot_zsh_whence] )) || { builtin whence "$@"; return }
  _dot_zsh_whence "$@"
}

type() {
  (( $+functions[_dot_zsh_whence] )) || { builtin type "$@"; return }
  _dot_zsh_whence -v "$@"
}
