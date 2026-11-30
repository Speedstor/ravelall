// The birds and the cat, drawn in a layer above the whole window.
//
// A bird whose pane is on screen sits on a ledge in that pane's top-right
// corner. Every other bird perches in the strip above its window's tab. The
// cat lives in the strip and never leaves it.

import { invoke } from "@tauri-apps/api/core";
import type { Terminal } from "@xterm/xterm";
import { BIRD_HEIGHT, BIRD_WIDTH, type BirdPose, birdSvg, blackCrow } from "./birds";
import { CAT_HEIGHT, CAT_WIDTH, type CatPose, catSvg } from "./cat";
import { type AgentState, PERCH_SLOT, type TmuxPane, type TmuxState } from "./state";

/** Instance colours, for beak and feet. Amber is reserved and not in here. */
const COLOURS = ["#6cb6ff", "#7ee787", "#ff8fc7", "#b392f0", "#4fd6be", "#c5cad6"];

const POSE: Record<AgentState, BirdPose> = { working: "stand", waiting: "hop", idle: "sleep" };

const TICK_MS = 320; // one animation frame of a sprite
const FLAP_MS = 230; // one wing beat
// A flight's length grows with its distance, within these limits.
const FLIGHT_MS_PER_PX = 3.4;
const FLIGHT_MIN_MS = 1100;
const FLIGHT_MAX_MS = 2600;
const TAKEOFF_DELAY_MS = 350; // pause after a window switch before birds leave
const TAKEOFF_SPREAD_MS = 450; // each bird adds a random share of this
const TAG_HEIGHT = 14;
const PANE_INSET = 8; // gap between a pane bird and the pane's right edge
const EDGE = 4; // the cat keeps this far from the window's sides
const CAT_STROLL = 28; // px per second
const CAT_HURRY = 110;
const CAT_YARD = 1 / 7; // share of the strip, at its right end, the cat wanders in
const LISTEN_MS = 8000; // how long the cat stays alert after a click
const CAT_GRIP = { x: 22, y: 4 }; // the scruff, where the pointer holds the cat
const CAT_GRAVITY = 1700; // px per second squared
const CAT_GLIDE = 260; // fastest a spread-out cat falls, px per second
const CAT_THROW_MIN = 250; // a release slower than this is a drop, not a throw
const CAT_THROW_SHARE = 0.5; // the cat is heavy: it keeps this much of the pointer's speed
const CAT_THROW_MAX = 950; // tops out about 265 px up
const CAT_SPREAD_AT = -350; // still rising this fast or slower: the legs go out

interface Bird {
  pane: TmuxPane;
  el: HTMLElement;
  sprite: HTMLElement;
  tag: HTMLElement;
  colour: string;
  x: number;
  y: number;
  /** Where it sits, e.g. "pane:@1" or "tab:@1". Empty until first placed. */
  place: string;
  /** Where it is drawn right now; differs from x, y only in flight. */
  px: number;
  py: number;
  flight: Flight | null;
  drawn: string;
}

interface Flight {
  fromX: number;
  fromY: number;
  toX: number;
  /** Take-off time; until then the bird stays where it was. */
  start: number;
  ms: number;
  distance: number;
}

/** Claude Code puts a status glyph before its title; the tag leaves it out. */
function tagText(title: string): string {
  return title.replace(/^[^\p{L}\p{N}]+/u, "").trim() || title.trim();
}

const COLOUR_KEY = "birdColourByPane";

function loadColours(): Map<string, number> {
  try {
    return new Map(JSON.parse(localStorage.getItem(COLOUR_KEY) ?? "[]"));
  } catch {
    return new Map();
  }
}

export function initOverlay(
  layer: HTMLElement,
  host: HTMLElement,
  perch: HTMLElement,
  term: Terminal,
  refocus: () => void,
) {
  const birds = new Map<string, Bird>();
  const alerts = new Map<string, HTMLElement>(); // amber borders, by pane id
  const colours = loadColours(); // pane id -> index into COLOURS
  const waitingSince = new Map<string, number>();
  const dismissed = new Set<string>(); // waiting panes the cat was dragged away from
  let tick = 0;

  // ---- birds ----

  function assignColours(state: TmuxState) {
    // A pane keeps its colour for as long as the pane exists, so an agent
    // restarted in the same pane comes back in the same colour.
    const panes = new Set(state.panes.map((p) => p.id));
    for (const id of colours.keys()) if (!panes.has(id)) colours.delete(id);
    const agents = state.panes.filter((p) => p.agent);
    for (const pane of agents) {
      if (colours.has(pane.id)) continue;
      // Take the colour the fewest current birds wear.
      const used = COLOURS.map(() => 0);
      for (const other of agents) {
        const index = colours.get(other.id);
        if (index !== undefined) used[index]++;
      }
      colours.set(pane.id, used.indexOf(Math.min(...used)));
    }
    localStorage.setItem(COLOUR_KEY, JSON.stringify([...colours]));
  }

  function addBird(pane: TmuxPane): Bird {
    const el = document.createElement("div");
    el.className = "bird";
    const tag = document.createElement("span");
    tag.className = "tag";
    const sprite = document.createElement("div");
    sprite.className = "sprite";
    el.append(tag, sprite);
    layer.append(el);
    const colour = COLOURS[(colours.get(pane.id) ?? 0) % COLOURS.length];
    tag.style.color = colour;
    tag.title = "Double-click to rename";
    tag.addEventListener("mousedown", (e) => e.preventDefault()); // keep focus in the terminal
    tag.addEventListener("dblclick", () => renameBird(pane.id));
    sprite.addEventListener("mousedown", (e) => e.preventDefault());
    sprite.addEventListener("click", () => {
      if (menu?.paneId === pane.id) closeMenu();
      else openMenu(pane.id);
    });
    return { pane, el, sprite, tag, colour, x: 0, y: 0, place: "", px: 0, py: 0, flight: null, drawn: "" };
  }

  /**
   * Let the user type a name over the bird's tag. Enter keeps it, and it then
   * stays whatever title the agent writes later; an empty name goes back to
   * the pane title. Escape or clicking elsewhere changes nothing.
   */
  function renameBird(paneId: string) {
    const bird = birds.get(paneId);
    if (!bird || bird.el.querySelector(".rename")) return;
    const input = document.createElement("input");
    input.className = "rename";
    input.value = bird.tag.textContent ?? "";
    input.maxLength = 40;
    input.spellcheck = false;
    input.style.color = bird.colour;
    bird.el.classList.add("renaming");
    bird.el.append(input);
    const close = () => {
      if (!input.isConnected) return;
      input.remove();
      bird.el.classList.remove("renaming");
      refocus();
    };
    input.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Enter") {
        void invoke("tmux_name_bird", { pane: paneId, name: input.value });
        close();
      } else if (e.key === "Escape") {
        close();
      }
    });
    input.addEventListener("blur", close);
    input.focus();
    input.select();
  }

  // The options a click on a bird brings up. One menu at a time.
  let menu: { paneId: string; el: HTMLElement } | null = null;

  function closeMenu() {
    menu?.el.remove();
    menu = null;
  }

  /**
   * Show the bird's options next to it: set its state by hand, say that you
   * are waiting on it, or rename it. A state set here lasts until the agent's
   * next hook writes its own.
   */
  function openMenu(paneId: string) {
    closeMenu();
    const bird = birds.get(paneId);
    if (!bird || bird.flight) return;
    const el = document.createElement("div");
    el.className = "bird-menu";
    el.addEventListener("mousedown", (e) => e.preventDefault()); // keep focus in the terminal
    const item = (label: string, run: () => void) => {
      const button = document.createElement("button");
      button.textContent = label;
      button.addEventListener("click", () => {
        closeMenu();
        run();
      });
      el.append(button);
    };
    for (const state of ["waiting", "working", "idle"] as const) {
      if (state === bird.pane.agent) continue;
      item(`Set to ${state}`, () => void invoke("tmux_set_bird_state", { pane: paneId, agent: state }));
    }
    // Only while the agent has not finished: after that there is nothing to
    // wait for.
    if (bird.pane.watch) {
      item("Stop waiting on it", () => void invoke("tmux_watch_bird", { pane: paneId, on: false }));
    } else if (bird.pane.agent !== "idle") {
      item("I'm waiting on it", () => void invoke("tmux_watch_bird", { pane: paneId, on: true }));
    }
    item("Rename", () => renameBird(paneId));
    layer.append(el);
    menu = { paneId, el };

    // Below a bird in the upper half of the window, above one in the lower
    // half, and inside the window's sides.
    const box = el.getBoundingClientRect();
    const below = bird.py + BIRD_HEIGHT / 2 < window.innerHeight / 2;
    const top = below ? bird.py + BIRD_HEIGHT + 6 : bird.py - TAG_HEIGHT - box.height - 4;
    const left = bird.px + BIRD_WIDTH / 2 - box.width / 2;
    el.style.left = `${Math.round(Math.max(EDGE, Math.min(left, window.innerWidth - box.width - EDGE)))}px`;
    el.style.top = `${Math.round(Math.max(EDGE, top))}px`;
  }

  // A press anywhere else, or Escape, puts the menu away. The bird's own
  // sprite is left to its click handler, which toggles.
  document.addEventListener(
    "pointerdown",
    (e) => {
      if (!menu || !(e.target instanceof Node)) return;
      if (menu.el.contains(e.target) || birds.get(menu.paneId)?.sprite.contains(e.target)) return;
      closeMenu();
    },
    true,
  );
  document.addEventListener(
    "keydown",
    (e) => {
      if (!menu || e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation(); // this Escape is for the menu, not the terminal
      closeMenu();
    },
    true,
  );

  function drawBird(bird: Bird, now = performance.now()) {
    const flight = bird.flight && now >= bird.flight.start ? bird.flight : null;
    const pose = flight ? "fly" : POSE[bird.pane.agent!];
    let frame = (pose === "sleep" ? Math.floor(tick / 3) : tick) % 2;
    // In flight the wings follow the flap cycle: frame 1 is the downstroke.
    if (flight) frame = Math.sin(flapPhase(flight, now)) > 0 ? 1 : 0;
    const mirrored = !!flight && flight.toX > flight.fromX;
    const key = `${pose}${frame}${mirrored}`;
    if (key === bird.drawn) return;
    bird.drawn = key;
    bird.sprite.innerHTML = birdSvg(pose, frame, blackCrow(bird.colour));
    bird.sprite.style.transform = mirrored ? "scaleX(-1)" : "";
  }

  function flapPhase(flight: Flight, now: number): number {
    return ((now - flight.start) / FLAP_MS) * 2 * Math.PI;
  }

  function putBird(bird: Bird, x: number, y: number) {
    bird.px = x;
    bird.py = y;
    bird.el.style.transform = `translate(${x}px, ${y}px)`;
  }

  /** Advance every flight. Returns true while any bird is still to land. */
  function stepFlights(now: number): boolean {
    let busy = false;
    for (const bird of birds.values()) {
      const flight = bird.flight;
      if (!flight) continue;
      if (now < flight.start) {
        busy = true; // still sitting where it was, about to take off
        continue;
      }
      const t = (now - flight.start) / flight.ms;
      if (t >= 1) {
        bird.flight = null;
        bird.el.classList.remove("flying");
        putBird(bird, bird.x, bird.y);
        drawBird(bird, now);
        continue;
      }
      busy = true;
      if (!bird.el.classList.contains("flying")) {
        // Take-off: from here on the bird is styled for where it is going.
        bird.el.classList.add("flying");
        bird.el.classList.toggle("in-pane", bird.place.startsWith("pane"));
      }
      // Speed up out of the start and slow down into the landing.
      const eased = t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
      // A shallow arc, plus a bob on every wing beat: up on the downstroke,
      // sinking on the upstroke. Both fade out at the two ends.
      const mid = Math.sin(Math.PI * t);
      const arc = Math.min(28, flight.distance * 0.08) * mid;
      const bob = 5 * Math.sin(flapPhase(flight, now)) * Math.min(1, mid * 3);
      putBird(
        bird,
        flight.fromX + (bird.x - flight.fromX) * eased,
        flight.fromY + (bird.y - flight.fromY) * eased - arc - bob,
      );
      drawBird(bird, now);
    }
    return busy;
  }

  function moveBird(bird: Bird, x: number, y: number, place: string) {
    const now = performance.now();
    const fresh = bird.place === "";
    const relocated = !fresh && place !== bird.place;
    bird.place = place;
    if (x === bird.x && y === bird.y && !relocated) return;
    if (menu?.paneId === bird.pane.id) closeMenu(); // the bird is moving away from it
    bird.x = x;
    bird.y = y;
    if (relocated) {
      // Fly between a tab and a pane. A bird takes a moment to notice the
      // window changed, and they do not all leave at once. One already in
      // the air turns round from where it is, without a second wait.
      const airborne = !!bird.flight && now >= bird.flight.start;
      const distance = Math.hypot(x - bird.px, y - bird.py);
      bird.flight = {
        fromX: bird.px,
        fromY: bird.py,
        toX: x,
        start: airborne ? now : now + TAKEOFF_DELAY_MS + Math.random() * TAKEOFF_SPREAD_MS,
        ms: Math.min(FLIGHT_MAX_MS, Math.max(FLIGHT_MIN_MS, distance * FLIGHT_MS_PER_PX)),
        distance,
      };
      bird.el.style.transition = "none";
      wake();
    } else if (bird.flight) {
      bird.flight.toX = x; // the landing spot shifted; stepFlights follows bird.x, bird.y
    } else {
      bird.el.classList.toggle("in-pane", place.startsWith("pane"));
      bird.el.style.transition = fresh ? "none" : "transform 150ms ease-out";
      putBird(bird, x, y);
      drawBird(bird);
    }
  }

  /** Top-left corner of the terminal grid and the size of one cell. */
  function grid() {
    const screen = host.querySelector<HTMLElement>(".xterm-screen");
    if (!screen || !term.cols || !term.rows) return null;
    const r = screen.getBoundingClientRect();
    if (!r.width || !r.height) return null;
    return { left: r.left, top: r.top, cw: r.width / term.cols, ch: r.height / term.rows };
  }

  function tabRect(windowId: string): DOMRect | null {
    return document.querySelector(`#tabbar .tab[data-window="${windowId}"]`)?.getBoundingClientRect() ?? null;
  }

  /** Put every bird and amber border where the current layout wants it. */
  function layout() {
    const g = grid();
    const floor = perch.getBoundingClientRect().bottom;
    const perched = new Map<string, Bird[]>();
    const waitingPanes = new Set<string>();

    for (const bird of birds.values()) {
      const pane = bird.pane;
      if (pane.visible && g) {
        const right = g.left + (pane.left + pane.width) * g.cw;
        const top = g.top + pane.top * g.ch;
        moveBird(bird, Math.round(right - BIRD_WIDTH - PANE_INSET), Math.round(top + TAG_HEIGHT + 2), `pane:${pane.window_id}`);
        if (pane.agent === "waiting") {
          waitingPanes.add(pane.id);
          let border = alerts.get(pane.id);
          if (!border) {
            border = document.createElement("div");
            border.className = "pane-alert";
            layer.prepend(border);
            alerts.set(pane.id, border);
          }
          border.style.left = `${g.left + pane.left * g.cw}px`;
          border.style.top = `${top}px`;
          border.style.width = `${pane.width * g.cw}px`;
          border.style.height = `${pane.height * g.ch}px`;
        }
      } else {
        const group = perched.get(pane.window_id) ?? [];
        group.push(bird);
        perched.set(pane.window_id, group);
      }
    }
    for (const [id, border] of alerts) {
      if (!waitingPanes.has(id)) {
        border.remove();
        alerts.delete(id);
      }
    }

    // The row of tabs scrolls when there are more than fit. Birds of a tab
    // that is out of view wait at the end of the row it went out by.
    const row = document.querySelector("#tabbar .tabs")?.getBoundingClientRect();
    for (const [windowId, group] of perched) {
      group.sort((a, b) => a.pane.index - b.pane.index);
      const tab = tabRect(windowId);
      const width = group.length * PERCH_SLOT;
      let centre = tab ? tab.left + tab.width / 2 : EDGE + width / 2;
      if (tab && row) centre = Math.max(row.left, Math.min(row.right, centre));
      const start = Math.max(EDGE, centre - width / 2);
      group.forEach((bird, i) => {
        const x = start + i * PERCH_SLOT + (PERCH_SLOT - BIRD_WIDTH) / 2;
        const max = window.innerWidth - BIRD_WIDTH - EDGE;
        moveBird(bird, Math.round(Math.min(x, max)), Math.round(floor - BIRD_HEIGHT), `tab:${windowId}`);
      });
    }
    wake();
  }

  function update(state: TmuxState) {
    assignColours(state);
    const agents = new Map(state.panes.filter((p) => p.agent).map((p) => [p.id, p]));
    for (const [id, bird] of birds) {
      if (!agents.has(id)) {
        if (menu?.paneId === id) closeMenu();
        bird.el.remove();
        birds.delete(id);
      }
    }
    for (const [id, pane] of agents) {
      const bird = birds.get(id) ?? addBird(pane);
      birds.set(id, bird);
      bird.pane = pane;
      bird.tag.textContent = pane.name || tagText(pane.title);
      bird.el.classList.toggle("watched", pane.watch);
      if (pane.agent === "waiting") {
        if (!waitingSince.has(id)) waitingSince.set(id, Date.now());
      }
    }
    for (const id of waitingSince.keys()) {
      if (agents.get(id)?.agent !== "waiting") {
        waitingSince.delete(id);
        dismissed.delete(id);
      }
    }
    layout();
    for (const bird of birds.values()) drawBird(bird);
  }

  // ---- cat ----

  const catEl = document.createElement("div");
  catEl.className = "cat";
  const catSprite = document.createElement("div");
  // Shown beside the cat after a click on it: starts a Claude Code session
  // that knows about all the others.
  const askButton = document.createElement("button");
  askButton.className = "ask";
  askButton.textContent = "+";
  askButton.title = "New Claude session that knows about the others";
  catEl.append(catSprite, askButton);
  layer.append(catEl);
  const cat = {
    x: Math.round(window.innerWidth * (1 - CAT_YARD / 2)),
    y: -1, // set on the first step
    goal: null as number | null, // where a free walk is heading
    rest: "sit" as CatPose,
    until: performance.now() + 4000, // when the current rest ends
    faceRight: false,
    dragging: false,
    vx: 0, // speed through the air after a release
    vy: 0,
    thrown: false, // released with a flick, as opposed to let go
    listeningUntil: 0, // non-zero after a click: alert, with the button out
    last: 0,
    drawn: "",
  };

  /** Where the cat should sit for the oldest waiting bird it has not been dragged away from. */
  function alertSpot(): { x: number; faceRight: boolean } | null {
    let oldest: Bird | null = null;
    for (const bird of birds.values()) {
      const since = waitingSince.get(bird.pane.id);
      if (since === undefined || dismissed.has(bird.pane.id)) continue;
      if (!oldest || since < waitingSince.get(oldest.pane.id)!) oldest = bird;
    }
    if (!oldest) return null;
    if (oldest.pane.visible) {
      // Its window is open: sit on that window's tab.
      const tab = tabRect(oldest.pane.window_id);
      if (!tab) return null;
      return { x: tab.left + tab.width / 2 - CAT_WIDTH / 2, faceRight: cat.faceRight };
    }
    // Its window is hidden: sit beside the bird, facing it, on the side
    // where no other perched bird is in the way (the right, if both are).
    const left = oldest.x - CAT_WIDTH + 6;
    const right = oldest.x + BIRD_WIDTH - 6;
    const free = (x: number) =>
      x >= EDGE &&
      x <= window.innerWidth - CAT_WIDTH - EDGE &&
      ![...birds.values()].some(
        (b) => b !== oldest && !b.pane.visible && b.x < x + CAT_WIDTH - 6 && b.x + BIRD_WIDTH > x + 6,
      );
    return free(right) || !free(left) ? { x: right, faceRight: false } : { x: left, faceRight: true };
  }

  function chooseRest(now: number) {
    const roll = Math.random();
    if (roll < 0.5) {
      cat.rest = "sit";
      cat.until = now + 4000 + Math.random() * 8000;
    } else if (roll < 0.8) {
      cat.rest = "sleep";
      cat.until = now + 20000 + Math.random() * 40000;
    } else {
      cat.rest = "play";
      cat.until = now + 3000 + Math.random() * 3000;
    }
  }

  function drawCat(pose: CatPose, now: number) {
    let frame = tick;
    if (pose === "walk") frame = Math.floor(now / 170);
    else if (pose === "sleep") frame = Math.floor(tick / 4);
    else if (pose === "sit") frame = tick % 12 === 0 ? 1 : 0; // a blink now and then
    frame %= 2;
    catEl.style.transform = `translate(${cat.x}px, ${cat.y}px)`;
    const key = `${pose}${frame}${cat.faceRight}`;
    if (key === cat.drawn) return;
    cat.drawn = key;
    catSprite.innerHTML = catSvg(pose, frame);
    (catSprite.firstElementChild as HTMLElement).style.transform = cat.faceRight ? "scaleX(-1)" : "";
  }

  /** A click makes the cat alert and brings out the button, for a few seconds. */
  function listen(on: boolean) {
    cat.listeningUntil = on ? performance.now() + LISTEN_MS : 0;
    catEl.classList.toggle("listening", on);
    // The button goes on the cat's left, unless that is off the window.
    catEl.classList.toggle("ask-right", cat.x < 40);
  }

  /** Advance the cat. Returns true while it is moving and wants another frame. */
  function stepCat(now: number): boolean {
    const dt = Math.min(0.05, (now - cat.last) / 1000);
    cat.last = now;
    if (cat.dragging) {
      drawCat("drag", now);
      return false;
    }
    const floor = perch.getBoundingClientRect().bottom - CAT_HEIGHT;
    const maxX = Math.max(EDGE, window.innerWidth - CAT_WIDTH - EDGE);
    const clampX = (x: number) => Math.min(maxX, Math.max(EDGE, x));
    cat.x = clampX(cat.x);

    // Let go of a drag: through the air and back to the strip. A thrown cat
    // goes up hanging as it was held, spreads its legs near the top and
    // glides down on them; a dropped one just falls.
    if (cat.y >= 0 && (cat.y < floor - 0.5 || cat.vy < 0)) {
      const spread = cat.thrown && cat.vy > CAT_SPREAD_AT;
      cat.vy += CAT_GRAVITY * dt;
      if (spread) {
        cat.vy = Math.min(cat.vy, CAT_GLIDE);
        cat.vx *= Math.exp(-1.2 * dt); // the air slows the drift too
      }
      cat.x += cat.vx * dt;
      if (cat.x < EDGE || cat.x > maxX) {
        cat.x = clampX(cat.x);
        cat.vx *= -0.4; // off the window's side
      }
      cat.y += cat.vy * dt;
      if (cat.y < 0) {
        cat.y = 0; // bumped the top of the window
        cat.vy = 0;
      }
      if (cat.y < floor) {
        if (!spread && Math.abs(cat.vx) > 40) cat.faceRight = cat.vx > 0;
        drawCat(spread ? "spread" : "drag", now);
        return true;
      }
      // Landed. A thrown cat lands in a crouch before it sits up.
      cat.rest = cat.thrown ? "play" : "sit";
      cat.until = now + (cat.thrown ? 700 : 4000);
      cat.vx = cat.vy = 0;
      cat.thrown = false;
    }
    cat.y = floor;

    if (cat.listeningUntil) {
      if (now < cat.listeningUntil) {
        drawCat("alert", now); // stays put, whatever else is going on
        return false;
      }
      listen(false);
    }

    const alert = alertSpot();
    let target: number | null = null;
    if (alert) {
      target = clampX(alert.x);
      cat.goal = null;
      cat.until = 0; // back to free time as soon as the alert is over
    } else if (cat.goal !== null) {
      target = cat.goal = clampX(cat.goal);
    }

    if (target !== null && Math.abs(target - cat.x) > 0.5) {
      const reach = (alert ? CAT_HURRY : CAT_STROLL) * dt;
      cat.faceRight = target > cat.x;
      cat.x += Math.min(reach, Math.max(-reach, target - cat.x));
      drawCat("walk", now);
      return true;
    }
    if (alert) {
      cat.faceRight = alert.faceRight;
      drawCat("sit", now);
      return false;
    }
    if (cat.goal !== null) {
      cat.goal = null; // arrived
      chooseRest(now);
    } else if (now > cat.until) {
      // Free time is spent behind the fence, in the right seventh of the
      // strip (the fence itself is drawn by index.html and styles.css). An
      // alert or a drag can leave the cat further left; it then walks back
      // before doing anything else.
      const home = Math.min(maxX, window.innerWidth * (1 - CAT_YARD));
      if (cat.x < home || Math.random() < 0.6) cat.goal = home + Math.random() * (maxX - home);
      else chooseRest(now);
    }
    drawCat(cat.rest, now);
    return cat.goal !== null;
  }

  let raf = 0;
  function run(now: number) {
    raf = 0;
    const flying = stepFlights(now);
    if (stepCat(now) || flying) raf = requestAnimationFrame(run);
  }
  function wake() {
    if (!raf) raf = requestAnimationFrame(run);
  }

  // Dragging. A press that does not move is not a drag and changes nothing.
  let press: { x: number; y: number } | null = null;
  let trail: { x: number; y: number; t: number }[] = []; // the pointer's last 100 ms
  catEl.addEventListener("mousedown", (e) => e.preventDefault()); // keep focus in the terminal
  catEl.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    catEl.setPointerCapture(e.pointerId);
    press = { x: e.clientX, y: e.clientY };
    trail = [];
  });
  catEl.addEventListener("pointermove", (e) => {
    if (!press) return;
    if (!cat.dragging) {
      if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < 3) return;
      cat.dragging = true;
      listen(false);
      catEl.classList.add("dragging");
      // Dragging the cat dismisses the alerts that are up right now.
      for (const id of waitingSince.keys()) dismissed.add(id);
    }
    const at = performance.now();
    trail.push({ x: e.clientX, y: e.clientY, t: at });
    while (at - trail[0].t > 100) trail.shift();
    cat.x = e.clientX - CAT_GRIP.x;
    cat.y = Math.max(0, e.clientY - CAT_GRIP.y);
    drawCat("drag", performance.now());
  });
  const release = () => {
    const clicked = press !== null && !cat.dragging;
    press = null;
    if (clicked) {
      listen(!cat.listeningUntil);
      wake();
    }
    if (cat.dragging) {
      cat.dragging = false;
      catEl.classList.remove("dragging");
      cat.goal = null;
      cat.rest = "sit";
      cat.until = performance.now() + 4000;
      // The pointer's speed over its last moments becomes the cat's. A
      // pointer that stopped before the release gives none.
      const now = performance.now();
      const first = trail[0];
      const last = trail[trail.length - 1];
      cat.vx = cat.vy = 0;
      if (first && last.t - first.t > 8 && now - last.t < 60) {
        const s = (last.t - first.t) / 1000;
        cat.vx = (last.x - first.x) / s;
        cat.vy = (last.y - first.y) / s;
      }
      const speed = Math.hypot(cat.vx, cat.vy);
      cat.thrown = speed > CAT_THROW_MIN;
      const keep = cat.thrown ? Math.min(CAT_THROW_SHARE, CAT_THROW_MAX / speed) : 0;
      cat.vx *= keep;
      cat.vy *= keep;
      wake();
    }
    refocus();
  };
  // The button is inside the cat's element: keep its presses from counting
  // as presses on the cat.
  askButton.addEventListener("pointerdown", (e) => e.stopPropagation());
  askButton.addEventListener("pointerup", (e) => e.stopPropagation());
  askButton.addEventListener("click", () => {
    listen(false);
    void invoke("tmux_ask_window");
    refocus();
    wake();
  });
  catEl.addEventListener("pointerup", release);
  catEl.addEventListener("pointercancel", release);

  setInterval(() => {
    tick++;
    for (const bird of birds.values()) drawBird(bird);
    wake();
  }, TICK_MS);
  wake();

  return { update, layout };
}
