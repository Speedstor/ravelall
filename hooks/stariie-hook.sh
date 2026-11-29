#!/bin/sh
# Claude Code hook: records what the agent in this tmux pane is doing, as the
# pane option @stariie_state (working | waiting | idle), with Claude Code's
# process id in @stariie_pid so the app can tell when the agent is gone. The
# stariie app reads both through tmux. Does nothing outside tmux.
#
# Usage: stariie-hook.sh working|waiting|idle|tool|end
#   tool  PreToolUse: waiting if the tool asks the user something, else working
#   end   the session is over: remove the state
[ -n "$TMUX_PANE" ] || exit 0
command -v tmux >/dev/null 2>&1 || exit 0

state=$1
if [ "$state" = tool ]; then
  # The hook input is JSON on stdin; only the tool name matters here.
  if grep -Eq '"tool_name"[[:space:]]*:[[:space:]]*"(AskUserQuestion|ExitPlanMode)"'; then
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

case "$state" in
  working|waiting|idle)
    tmux set-option -p -t "$TMUX_PANE" @stariie_pid "$(agent_pid)" \; \
         set-option -p -t "$TMUX_PANE" @stariie_state "$state" ;;
  end)
    tmux set-option -p -u -t "$TMUX_PANE" @stariie_state \; \
         set-option -p -u -t "$TMUX_PANE" @stariie_pid ;;
esac
exit 0
