# Written by gf, which starts its shells with ZDOTDIR here: it overwrites
# changes. Hands over to your own startup files, then tells gf when a command
# starts and how it ends (OSC 133). Off: `shell_integration = false` under
# `[terminal]` in gf's settings file.
if [[ -n "${GF_ZDOTDIR+x}" ]]; then
  'builtin' 'export' ZDOTDIR="$GF_ZDOTDIR"
  'builtin' 'unset' GF_ZDOTDIR
else
  'builtin' 'unset' ZDOTDIR
fi
if [[ -o interactive ]]; then
  _gf_preexec() {
    'builtin' 'printf' '\e]133;C;aid=%s\a' "$$"
    _gf_ran=1
  }
  _gf_precmd() {
    'builtin' 'local' exit_code=$?
    (( ${_gf_ran:-0} )) && 'builtin' 'printf' '\e]133;D;%s;aid=%s\a' "$exit_code" "$$"
    _gf_ran=0
  }
  'builtin' 'typeset' -ga precmd_functions preexec_functions
  precmd_functions=(_gf_precmd $precmd_functions)
  preexec_functions+=(_gf_preexec)
fi
if [[ -r "${ZDOTDIR-$HOME}/.zshenv" ]]; then
  'builtin' 'source' "${ZDOTDIR-$HOME}/.zshenv"
fi
