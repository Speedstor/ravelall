// What a touch screen needs that a mouse and a window do not.
import type { Terminal } from "@xterm/xterm";

/**
 * Keep the page inside what the on-screen keyboard leaves visible, so that
 * the foot of the terminal, the tab bar and the key row sit just above the
 * keyboard instead of behind it. Sets `--app-height` and the body class
 * `keyboard` while the keyboard is up.
 */
export function followKeyboard() {
  const view = window.visualViewport;
  // The tallest the visible area has been at this width. Where the webview
  // itself shrinks for the keyboard, this is the only record of its height.
  let tallest = 0;
  let width = 0;
  const fit = () => {
    const height = Math.round(view?.height ?? window.innerHeight);
    const wide = Math.round(view?.width ?? window.innerWidth);
    if (wide !== width) {
      width = wide; // turned, or resized beside another app
      tallest = 0;
    }
    tallest = Math.max(tallest, height);
    const whole = Math.max(tallest, window.innerHeight);
    document.documentElement.style.setProperty("--app-height", `${height}px`);
    document.body.classList.toggle("keyboard", whole - height > 120);
    // The webview scrolls the page to show the focused field; the page has
    // already made room, so put it back.
    window.scrollTo(0, 0);
  };
  view?.addEventListener("resize", fit);
  view?.addEventListener("scroll", () => window.scrollTo(0, 0));
  window.addEventListener("resize", fit);
  fit();
}

/** Rows a finger travels for one notch of a mouse wheel. */
const ROWS_PER_NOTCH = 3;
/** A touch that moves less than this many pixels is a tap. */
const TAP_SLOP = 8;

/**
 * One finger dragged up or down over the terminal turns the mouse wheel, as
 * far as the program in the terminal listens to the mouse (tmux with `mouse
 * on` does: it scrolls the pane under the finger). A tap is left alone and
 * arrives as a click.
 */
export function scrollByTouch(host: HTMLElement, term: Terminal) {
  let finger: { id: number; y: number; travelled: number } | null = null;
  let carry = 0;
  host.addEventListener(
    "touchstart",
    (e) => {
      const touch = e.touches.length === 1 ? e.touches[0] : null;
      finger = touch ? { id: touch.identifier, y: touch.clientY, travelled: 0 } : null;
      carry = 0;
    },
    { passive: true },
  );
  host.addEventListener(
    "touchmove",
    (e) => {
      const touch = finger && [...e.touches].find((t) => t.identifier === finger!.id);
      if (!finger || !touch) return;
      const moved = touch.clientY - finger.y;
      finger.y = touch.clientY;
      finger.travelled += Math.abs(moved);
      if (finger.travelled < TAP_SLOP) return;
      e.preventDefault(); // a drag, not a tap: no click follows
      const screen = host.querySelector<HTMLElement>(".xterm-screen");
      if (!screen || term.modes.mouseTrackingMode === "none") return;
      carry += moved;
      const notch = (screen.clientHeight / term.rows) * ROWS_PER_NOTCH;
      while (notch > 0 && Math.abs(carry) >= notch) {
        // A finger moving down pulls earlier lines into view: wheel up.
        const up = carry > 0;
        carry += up ? -notch : notch;
        // xterm.js turns the wheel into the report the program asked for.
        screen.dispatchEvent(
          new WheelEvent("wheel", {
            deltaY: up ? -1 : 1,
            deltaMode: WheelEvent.DOM_DELTA_LINE,
            clientX: touch.clientX,
            clientY: touch.clientY,
            bubbles: true,
            cancelable: true,
          }),
        );
      }
    },
    { passive: false },
  );
  const lift = () => (finger = null);
  host.addEventListener("touchend", lift);
  host.addEventListener("touchcancel", lift);
}
