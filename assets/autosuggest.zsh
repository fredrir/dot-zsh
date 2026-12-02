_dot_zsh_autosuggest_key() {
  emulate -L zsh
  local name
  REPLY=${(pj:\n:)${(@kv)widgets}}
  for name in ${(ok)parameters[(I)(_|)ZSH_AUTOSUGGEST_*]}; do
    REPLY+=$'\n'$name:${parameters[$name]}=${(Pkvj:\0:)name}
  done
}
