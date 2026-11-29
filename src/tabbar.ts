import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface TmuxWindow {
  id: string;
  index: number;
  active: boolean;
  name: string;
}

type AgentState = "working" | "waiting" | "idle";

interface TmuxPane {
  id: string;
  window_id: string;
  index: number;
  left: number;
  top: number;
  width: number;
  height: number;
  agent: AgentState | null;
  title: string;
}

interface TmuxState {
  session_id: string;
  session_name: string;
  windows: TmuxWindow[];
  panes: TmuxPane[];
}

// Stand-ins until the birds are drawn (build step 4).
const MARK: Record<AgentState, string> = { working: "●", waiting: "!", idle: "z" };

/** Draws the app's own tab bar from the control client's window list. */
export async function initTabBar(bar: HTMLElement, refocus: () => void) {
  // Clicking the bar must not take keyboard focus away from the terminal.
  bar.addEventListener("mousedown", (e) => e.preventDefault());

  const session = document.createElement("span");
  session.className = "session";
  const tabs = document.createElement("div");
  tabs.className = "tabs";
  const add = document.createElement("button");
  add.className = "tab add";
  add.textContent = "+";
  add.title = "New window";
  add.addEventListener("click", () => {
    void invoke("tmux_new_window");
    refocus();
  });
  const count = document.createElement("span");
  count.className = "count";
  bar.replaceChildren(session, tabs, add, count);

  function render(state: TmuxState) {
    session.textContent = state.session_name;
    const agents = state.panes.filter((p) => p.agent);
    const waiting = agents.filter((p) => p.agent === "waiting").length;
    count.textContent = agents.length
      ? `${agents.length} ${agents.length === 1 ? "bird" : "birds"}` +
        (waiting ? ` · ${waiting} waiting` : "")
      : "";
    count.classList.toggle("waiting", waiting > 0);
    tabs.replaceChildren(
      ...state.windows.map((w) => {
        const tab = document.createElement("button");
        tab.className = w.active ? "tab active" : "tab";
        tab.dataset.window = w.id;
        const index = document.createElement("span");
        index.className = "index";
        index.textContent = String(w.index);
        const name = document.createElement("span");
        name.className = "name";
        name.textContent = w.name;
        tab.append(index, name);
        // One mark per agent in this window, in pane order.
        const here = agents
          .filter((p) => p.window_id === w.id)
          .sort((a, b) => a.index - b.index);
        for (const pane of here) {
          const mark = document.createElement("span");
          mark.className = `agent ${pane.agent}`;
          mark.textContent = MARK[pane.agent!];
          mark.title = `${pane.title}: ${pane.agent}`;
          tab.append(mark);
        }
        if (here.some((p) => p.agent === "waiting")) tab.classList.add("waiting");
        tab.addEventListener("click", () => {
          void invoke("tmux_select_window", { id: w.id });
          refocus();
        });
        return tab;
      }),
    );
  }

  await listen<TmuxState>("tmux-state", (event) => render(event.payload));
}
