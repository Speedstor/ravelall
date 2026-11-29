import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface TmuxWindow {
  id: string;
  index: number;
  active: boolean;
  name: string;
}

interface TmuxState {
  session_id: string;
  session_name: string;
  windows: TmuxWindow[];
}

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
  bar.replaceChildren(session, tabs, add);

  function render(state: TmuxState) {
    session.textContent = state.session_name;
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
