// What the control client reports (see src-tauri/src/control.rs).

export type AgentState = "working" | "waiting" | "idle";

export interface TmuxWindow {
  id: string;
  index: number;
  active: boolean;
  name: string;
}

/** Position and size are in terminal cells, relative to the window. */
export interface TmuxPane {
  id: string;
  window_id: string;
  index: number;
  left: number;
  top: number;
  width: number;
  height: number;
  agent: AgentState | null;
  /** On screen: in the current window and not hidden by a zoomed pane. */
  visible: boolean;
  /** Name the user gave the bird; empty when it goes by the pane title. */
  name: string;
  /** The session started from the cat, which knows about the others. */
  ask: boolean;
  /** The user is waiting on it: it goes to waiting, not idle, when it finishes. */
  watch: boolean;
  title: string;
}

export interface TmuxState {
  /** The machine tmux runs on; empty for this computer. */
  host: string;
  session_id: string;
  session_name: string;
  windows: TmuxWindow[];
  panes: TmuxPane[];
}

/** Width one bird takes when it perches above a tab, in CSS pixels. */
export const PERCH_SLOT = 64;
