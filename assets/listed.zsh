_dot_zsh_listed() {
  builtin unset _dot_zsh_listing
  builtin typeset -g _dot_zsh_listed_failed=
  _dot_zsh_listed_plain "$1" || builtin return 0
  : 2>/dev/null <<<'' || builtin return 0
  _dot_zsh_listed_to =(<<<'') "$1"
  builtin true
}
_dot_zsh_listed_plain() {
  builtin zmodload -e zsh/parameter || builtin return 1
  builtin local word name=
  for word in "${(@s: :)1}"; do
    [[ $word == \'* ]] && builtin continue
    (( ${+galiases[$word]} )) && builtin return 1
    [[ -n $name ]] && builtin continue
    (( ${+aliases[$word]} + ${+functions[$word]} )) && builtin return 1
    [[ ${builtins[$word]-} == defined ]] || builtin return 1
    [[ $word == builtin ]] || name=$word
  done
  builtin return 0
}
_dot_zsh_listed_to() {
  builtin eval "$2" >| "$1" || builtin typeset -g _dot_zsh_listed_failed=1
  builtin typeset -g _dot_zsh_listing="$(<"$1")"
}
builtin functions -Ms _dot_zsh_listed
