// The keys an on-screen keyboard lacks: Esc, Tab, Ctrl, Alt, the arrows. On a
// phone or tablet they sit in a row just above the keyboard, while it is up.
import { readText } from "@tauri-apps/plugin-clipboard-manager";
import type { Terminal } from "@xterm/xterm";

/**
 * Builds the row. `send` passes bytes to the terminal client. Returns the
 * function that typed text goes through, so that an armed Ctrl or Alt
 * applies to the next key from the on-screen keyboard.
 */
export function initKeys(
  row: HTMLElement,
  term: Terminal,
  send: (data: string) => void,
): { apply: (data: string) => string } {
  // Ctrl and Alt are pressed before the key they change, and let go by it.
  const armed = { ctrl: false, alt: false };
  const buttons: Partial<Record<keyof typeof armed, HTMLElement>> = {};
  function arm(which: keyof typeof armed, on: boolean) {
    armed[which] = on;
    buttons[which]?.classList.toggle("armed", on);
  }
  function disarm() {
    arm("ctrl", false);
    arm("alt", false);
  }

  function key(label: string, name: string, press: () => void, repeats = false) {
    const button = document.createElement("button");
    button.textContent = label;
    button.setAttribute("aria-label", name);
    let timer = 0;
    const stop = () => clearTimeout(timer); // also ends the interval
    button.addEventListener("pointerdown", (e) => {
      e.preventDefault(); // the keyboard must stay up
      press();
      if (repeats) {
        stop();
        timer = window.setTimeout(() => (timer = window.setInterval(press, 70)), 400);
      }
    });
    for (const type of ["pointerup", "pointercancel", "pointerleave"]) {
      button.addEventListener(type, stop);
    }
    // A touch must not take the focus from the terminal either.
    button.addEventListener("touchstart", (e) => e.preventDefault(), { passive: false });
    button.addEventListener("mousedown", (e) => e.preventDefault());
    row.append(button);
    return button;
  }

  /** A key that is the same with or without Ctrl; Alt puts Escape in front. */
  const plain = (data: string) => () => {
    send((armed.alt ? "\x1b" : "") + data);
    disarm();
  };
  /** An arrow, as the program in the terminal asked for arrows to be sent. */
  const arrow = (letter: string) => () => {
    const modifier = 1 + (armed.alt ? 2 : 0) + (armed.ctrl ? 4 : 0);
    if (modifier > 1) send(`\x1b[1;${modifier}${letter}`);
    else send(`\x1b${term.modes.applicationCursorKeysMode ? "O" : "["}${letter}`);
    disarm();
  };

  key("esc", "Escape", plain("\x1b"));
  key("tab", "Tab", plain("\t"));
  key("⇧tab", "Shift Tab", plain("\x1b[Z"));
  buttons.ctrl = key("ctrl", "Control, for the next key", () => arm("ctrl", !armed.ctrl));
  buttons.alt = key("alt", "Alt, for the next key", () => arm("alt", !armed.alt));
  key("←", "Left", arrow("D"), true);
  key("↓", "Down", arrow("B"), true);
  key("↑", "Up", arrow("A"), true);
  key("→", "Right", arrow("C"), true);
  key("paste", "Paste", () => {
    void readText().then(
      (text) => {
        if (text) term.paste(text);
      },
      () => {},
    );
  });
  key("hide", "Hide the keyboard", () => {
    disarm();
    term.blur();
  });

  function apply(data: string): string {
    if (!armed.ctrl && !armed.alt) return data;
    // Only a single typed character is a key: not an answer the terminal
    // itself gives a program, and not pasted text.
    if ([...data].length !== 1) return data;
    let out = data;
    if (armed.ctrl) {
      const code = data.toUpperCase().charCodeAt(0);
      if (code >= 0x40 && code <= 0x5f) out = String.fromCharCode(code & 0x1f);
      else if (data === " ") out = "\x00";
      else if (data === "?") out = "\x7f";
    }
    if (armed.alt) out = "\x1b" + out;
    disarm();
    return out;
  }

  return { apply };
}
