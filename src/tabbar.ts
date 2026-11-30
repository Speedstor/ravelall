import { invoke } from "@tauri-apps/api/core";
import { pickerOpen, togglePicker, type Connection } from "./connect";
import { PERCH_SLOT, type TmuxState } from "./state";

/**
 * Builds the app's own tab bar. Returns the function that redraws it from the
 * control client's window list.
 */
export function initTabBar(
  bar: HTMLElement,
  refocus: () => void,
  connect: (connection: Connection) => void,
): {
  render: (state: TmuxState) => void;
  notice: (text: string) => void;
  /** Open the picker of machines, if it is not open. */
  pick: () => void;
} {
  // Clicking the bar must not take keyboard focus away from the terminal.
  bar.addEventListener("mousedown", (e) => e.preventDefault());

  // The session name, with the machine in front when it is another one. A
  // click picks where tmux runs.
  const session = document.createElement("button");
  session.className = "session";
  session.title = "Show tmux on this computer or over SSH";
  let host = "";
  session.addEventListener("click", () => void togglePicker(session, host, connect, refocus));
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
  const notice = document.createElement("span");
  notice.className = "notice";
  const count = document.createElement("span");
  count.className = "count";
  const clock = document.createElement("span");
  clock.className = "clock";
  bar.replaceChildren(session, tabs, add, notice, count, clock);

  // Time and date, as tmux's status line showed them: 19:35 28-Nov-26.
  const two = (n: number) => String(n).padStart(2, "0");
  const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  function showTime() {
    const now = new Date();
    clock.textContent =
      `${two(now.getHours())}:${two(now.getMinutes())} ` +
      `${two(now.getDate())}-${MONTHS[now.getMonth()]}-${two(now.getFullYear() % 100)}`;
    // Run again just after the minute turns.
    setTimeout(showTime, 60_000 - (now.getSeconds() * 1000 + now.getMilliseconds()) + 50);
  }
  showTime();

  // The window shown, to bring its tab into view when it changes.
  let shown = "";

  function render(state: TmuxState) {
    host = state.host;
    const full = [state.host, state.session_name].filter(Boolean).join(" · ") || "tmux";
    // A touch screen's bar is short of room: there the session's name alone
    // stands for the connection, and the picker says which machine it is.
    const touch = document.body.classList.contains("touch");
    session.textContent = touch ? state.session_name || state.host || "tmux" : full;
    session.setAttribute("aria-label", full);
    document.body.classList.toggle("remote", Boolean(state.host));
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
        const here = agents.filter((p) => p.window_id === w.id);
        // Birds whose pane is not on screen perch above the tab (drawn by
        // the overlay); the tab widens to fit them.
        const perched = here.filter((p) => !p.visible).length;
        if (perched) tab.style.minWidth = `${perched * PERCH_SLOT}px`;
        if (here.some((p) => p.agent === "waiting")) tab.classList.add("waiting");
        tab.addEventListener("click", () => {
          void invoke("tmux_select_window", { id: w.id });
          refocus();
        });
        return tab;
      }),
    );
    // More tabs than fit are reached by scrolling the row.
    const active = state.windows.find((w) => w.active)?.id ?? "";
    if (active !== shown) {
      shown = active;
      tabs.querySelector(".tab.active")?.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }

  return {
    render,
    notice: (text) => (notice.textContent = text),
    pick: () => {
      if (!pickerOpen()) void togglePicker(session, host, connect, refocus);
    },
  };
}
