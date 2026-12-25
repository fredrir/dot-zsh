typeset -gU path PATH
typeset -gU plugins
typeset -gaU zsh_plugin_path
typeset -gaU zsh_plugin_sources
typeset -gU fpath

add_path() {
  local -a valid_paths=()
  local dir
  for dir in "$@"; do
    [[ -d "$dir" ]] && valid_paths+=("$dir")
  done
  path=("${valid_paths[@]}" "${path[@]}")
}

add_plugin_path() {
  local dir
  for dir in "$@"; do
    [[ -d $dir ]] && zsh_plugin_path+=("$dir")
  done
  return 0
}

add_plugins() {
  local spec name dir file
  for spec in "$@"; do
    name=${spec##*:}
    ((${+commands[${spec%%:*}]})) || continue

    for dir in "${zsh_plugin_path[@]}"; do
      for file in "$dir/$name/$name.zsh" "$dir/$name.zsh"; do
        [[ -f $file && -r $file ]] || continue
        zsh_plugin_sources+=("$file")
        continue 3
      done
    done

    [[ -n ${ZSH-} && -d $ZSH/plugins/$name ]] && plugins+=("$name")
  done
  return 0
}

has_cmd() { (($+commands[$1])); }

add_fpath() {
  local dir
  for dir in "$@"; do
    [[ -d "$dir" ]] && fpath=("$dir" "${fpath[@]}")
  done
  return 0
}

cached_eval() {
  () {
    local cache=$1 bin=${commands[$2]:-$2} partial=$1.$$
    shift
    [[ -f $bin && -x $bin ]] || return
    [[ -f $cache && ! $bin -nt $cache ]] && return
    [[ -d ${cache:h} ]] || command mkdir -p -- "${cache:h}" || return
    {
      "$@" >|"$partial" 2>/dev/null </dev/null || { (($? < 128)) && : >|"$partial" } &&
        command mv -f -- "$partial" "$cache"
    } always {
      [[ -e $partial ]] && command rm -f -- "$partial"
    }
  } "${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/eval/$1.zsh" "${@:2}" || return 0
  source "${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/eval/$1.zsh" "${@:2}"
}

typeset -ga _defer_queue

defer() {
  (($#_defer_queue)) || _defer_schedule
  if ((${+_defer_at})); then
    _defer_queue[_defer_at,_defer_at-1]=("$*")
    ((_defer_at++))
  else
    _defer_queue+=("$*")
  fi
}

_defer_schedule() {
  local fd
  exec {fd}</dev/null
  zle -F -w $fd _defer_flush
  autoload -Uz add-zle-hook-widget
  add-zle-hook-widget line-init _defer_typeahead
  add-zle-hook-widget line-finish _defer_drain
}

_defer_unhook() {
  add-zle-hook-widget -d line-init _defer_typeahead
  add-zle-hook-widget -d line-finish _defer_drain
}

_defer_typeahead() {
  ((KEYS_QUEUED_COUNT || PENDING)) && _defer_drain
  return 0
}

_defer_drain() {
  while (($#_defer_queue)); do _defer_next; done
  _defer_unhook
}

_defer_next() {
  local -i _defer_at=2
  if [[ -o monitor ]]; then
    unsetopt monitor
    { () { eval "$_defer_queue[1]" } || : } always { setopt monitor }
  else
    () { eval "$_defer_queue[1]" } || :
  fi
  shift _defer_queue
}

_defer_flush() {
  () {
    local fd=$1
    zle -F $fd
    exec {fd}<&-
  } $1

  while (($#_defer_queue)); do
    _defer_next
    ((KEYS_QUEUED_COUNT || PENDING)) && {
      _defer_schedule
      return
    }
  done

  _defer_unhook
  (($+functions[_zsh_autosuggest_start])) && _zsh_autosuggest_start
  zle reset-prompt
}
zle -N _defer_flush
