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
#
# @ravelall_watch is set by the app when the user says they are waiting on
# this agent: 1 means that when the agent finishes, the pane goes to waiting
# instead of idle. It is then "done", which keeps the pane waiting until the
# agent is given something new to do.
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

# What to do with @ravelall_watch: nothing, mark it done, or remove it.
watch_to=
case "$state" in
  working|idle)
    watch=$(tmux show-options -pqv -t "$TMUX_PANE" @ravelall_watch 2>/dev/null)
    if [ "$state" = working ]; then
      [ "$watch" = done ] && watch_to=unset
    elif printf %s "$input" | grep -Eq '"hook_event_name"[[:space:]]*:[[:space:]]*"SessionStart"'; then
      # A new conversation: what the user was waiting on is over. One still
      # to come (set while the agent works, then a compaction) is kept.
      [ "$watch" = done ] && watch_to=unset
    elif [ "$watch" = 1 ]; then
      state=waiting watch_to=done
    elif [ "$watch" = done ]; then
      state=waiting
    fi ;;
esac

case "$state" in
  working|waiting|idle)
    set -- set-option -p -t "$TMUX_PANE" @ravelall_pid "$(agent_pid)" \; \
           set-option -p -t "$TMUX_PANE" @ravelall_state "$state"
    case "$watch_to" in
      done) set -- "$@" \; set-option -p -t "$TMUX_PANE" @ravelall_watch done ;;
      unset) set -- "$@" \; set-option -p -u -t "$TMUX_PANE" @ravelall_watch ;;
    esac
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
         set-option -p -u -t "$TMUX_PANE" @ravelall_ask \; \
         set-option -p -u -t "$TMUX_PANE" @ravelall_watch ;;
esac
exit 0
