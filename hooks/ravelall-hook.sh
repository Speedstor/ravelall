#!/bin/sh
# Claude Code hook: records what the agent in this tmux pane is doing, as the
# pane option @ravelall_state (working | waiting | idle), with Claude Code's
# process id in @ravelall_pid so the app can tell when the agent is gone, and
# the path of the session's transcript in @ravelall_transcript so a session
# started from the cat can look at what this one did. The ravelall app reads
# them through tmux. Does nothing outside tmux.
#
# Usage: ravelall-hook.sh working|waiting|idle|tool|end
#   tool  PreToolUse: waiting if the tool asks the user something, else working
#   end   the session is over: remove the state
[ -n "$TMUX_PANE" ] || exit 0
command -v tmux >/dev/null 2>&1 || exit 0

# The hook input is JSON on stdin.
input=
[ -t 0 ] || input=$(cat)

state=$1
if [ "$state" = tool ]; then
  if printf %s "$input" | grep -Eq '"tool_name"[[:space:]]*:[[:space:]]*"(AskUserQuestion|ExitPlanMode)"'; then
    state=waiting
  else
    state=working
  fi
fi

# Claude Code runs hooks through a shell, so climb past shells to reach it.
agent_pid() {
  pid=$PPID
  for _ in 1 2 3 4; do
    case "$(ps -o comm= -p "$pid" 2>/dev/null)" in
      sh|bash|zsh|dash|*/sh|*/bash|*/zsh|*/dash|-*) pid=$(ps -o ppid= -p "$pid" | tr -d ' ') ;;
      *) break ;;
    esac
  done
  echo "$pid"
}

transcript=$(printf %s "$input" |
  grep -o '"transcript_path"[[:space:]]*:[[:space:]]*"[^"]*"' | head -1 |
  sed 's/^"transcript_path"[[:space:]]*:[[:space:]]*"//; s/"$//')

case "$state" in
  working|waiting|idle)
    set -- set-option -p -t "$TMUX_PANE" @ravelall_pid "$(agent_pid)" \; \
           set-option -p -t "$TMUX_PANE" @ravelall_state "$state"
    [ -n "$transcript" ] &&
      set -- "$@" \; set-option -p -t "$TMUX_PANE" @ravelall_transcript "$transcript"
    # The app sets RAVELALL_ASK for the session it starts from the cat.
    [ -n "$RAVELALL_ASK" ] &&
      set -- "$@" \; set-option -p -t "$TMUX_PANE" @ravelall_ask 1
    tmux "$@" ;;
  end)
    tmux set-option -p -u -t "$TMUX_PANE" @ravelall_state \; \
         set-option -p -u -t "$TMUX_PANE" @ravelall_pid \; \
         set-option -p -u -t "$TMUX_PANE" @ravelall_transcript \; \
         set-option -p -u -t "$TMUX_PANE" @ravelall_ask ;;
esac
exit 0
