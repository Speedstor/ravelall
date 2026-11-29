// Crow sprites, drawn as vector shapes so they stay sharp at any pixel
// density. Each sprite is a 40x32 box, the bird faces left and stands on the
// bottom edge. Reference photos are credited in DESIGN.md.

export type BirdPose = "stand" | "peck" | "hop" | "sleep" | "fly";

/** How many frames each pose has. */
export const BIRD_FRAMES: Record<BirdPose, number> = {
  stand: 1,
  peck: 2, // working
  hop: 2, // waiting on the user, with "!"
  sleep: 2, // idle, with "zz"
  fly: 2, // moving between a tab and a pane
};

export const BIRD_WIDTH = 40;
export const BIRD_HEIGHT = 32;

export interface BirdPalette {
  /** Head, body and tail. */
  dark: string;
  /** Wings: a little lighter than `dark`, for the sheen. */
  wing: string;
  /** Beak, legs and feet: the instance colour. */
  beak: string;
  /** Thin outline that keeps a dark bird visible on a dark background. */
  rim: string;
  eye: string;
}

const AMBER = "#ffb000"; // reserved for "needs you"
const DARK = "#1f212c";
const WING = "#343a56";
const RIM = "#8389ab";

/** An all-black crow whose beak and feet carry the instance colour. */
export function blackCrow(colour: string): BirdPalette {
  return { dark: DARK, wing: WING, beak: colour, rim: RIM, eye: "#e8eaf2" };
}

interface Rig {
  /** Moves the whole bird; negative is up. */
  dy: number;
  /** Tips the body about the hip, in degrees; negative is head down. */
  body: number;
  /** Extra head turn about the neck. */
  head: number;
  /** Pulls the head towards the body. */
  tuck: number;
  legs: "stand" | "bent" | "tucked" | "none";
  wing: "folded" | "lifted" | "up" | "down";
  eye: "open" | "closed";
  icon?: "alert" | "zz" | "zz2";
}

const BASE: Rig = {
  dy: 0,
  body: 0,
  head: 0,
  tuck: 0,
  legs: "stand",
  wing: "folded",
  eye: "open",
};

const RIGS: Record<BirdPose, Partial<Rig>[]> = {
  stand: [{}],
  peck: [
    { body: -8, head: -6 },
    { body: -30, head: -22 },
  ],
  hop: [
    { legs: "bent", dy: 1, icon: "alert" },
    { legs: "tucked", dy: -4, wing: "lifted", icon: "alert" },
  ],
  sleep: [
    { legs: "none", dy: 5, body: -8, tuck: 3, eye: "closed", icon: "zz" },
    { legs: "none", dy: 5, body: -8, tuck: 3, eye: "closed", icon: "zz2" },
  ],
  fly: [
    { legs: "tucked", dy: 2, body: -24, head: 14, wing: "up" },
    { legs: "tucked", dy: -4, body: -24, head: 14, wing: "down" },
  ],
};

const HIP = "21 24";
const NECK = "13 13";

// Shapes for the standing bird. Poses move these, they do not redraw them.
const TORSO = "M12 13C16 10 23 12 31 20L30 23C25 26.5 15 26.5 11.5 21C10.5 18 10.5 15 12 13Z";
const TAIL = "M27 18.5L39 25.5L37.5 27.5L26 23.5Z";
const BIB = "M7.5 11C8 15 9.5 18.5 12.5 20.5L14.5 13Z";
const BEAK = "M7.6 6.6Q3.4 6.8 0.8 10.3L7.4 11.4Z";
const WINGS = {
  folded: "M17 16.5C21 14.5 27 17 36 24C29 24.8 21 24.3 18 21.8C17 20.2 16.5 18.2 17 16.5Z",
  lifted: "M17 16C21 12 29 12 37 17.5C30 21 22 23.5 18 21.8C17 20 16.5 18 17 16Z",
  up: "M15 15C16 9 21 3 30 -1L28.5 2.5L33 1.5L30.5 5L34.5 5C32 11 27 16 24 19C21 20 17 18.5 15 15Z",
  down: "M15 15C17 21 22 27 31 30L29 26.5L33.5 27L30.5 23.5L34 23C31 19 27 16 24 14.5Z",
};
// The far wing shows only in flight, behind the body.
const FAR_WINGS = {
  up: "M14 14C13 8 15 3 21 -2L20.5 1.5L24 0L22.5 4C22 9 21 13 20 16Z",
  down: "M14 16C14 21 17 26 23 29L22 25.5L25.5 26C24 22 22 18 20 15Z",
};
const LEGS = {
  // Each leg: shin, then front toe and back toe.
  stand: "M19 24.5L18 30.5M18 30.5H14.5M18 30.5L20 31M23.5 24.5L22.5 30.5M22.5 30.5H19M22.5 30.5L24.5 31",
  bent: "M19 24.5L17.5 29.5M17.5 29.5H14M17.5 29.5L19.5 30M23.5 24.5L22 29.5M22 29.5H18.5M22 29.5L24 30",
  tucked: "M20 24.5L23 27.5L20.5 28.5M24 24L27 26.5L24.5 27.5",
};

function icon(kind: Rig["icon"]): string {
  if (kind === "alert") {
    return `<g fill="${AMBER}"><path d="M33.4 0.5h3.2l-.6 7.5h-2z"/><circle cx="35" cy="10.6" r="1.5"/></g>`;
  }
  if (kind === "zz" || kind === "zz2") {
    const lift = kind === "zz2" ? -1.5 : 0;
    return (
      `<g fill="none" stroke="#a9aec6" stroke-width="1.1" stroke-linecap="round" stroke-linejoin="round" transform="translate(0 ${lift})">` +
      `<path d="M21 13h3l-3 3.5h3"/><path d="M27 5h4.5l-4.5 5h4.5"/></g>`
    );
  }
  return "";
}

/**
 * The bird's shapes. With `rim` set, every shape is drawn in that one colour
 * with a thick stroke: laid under the real bird, it leaves a thin outline
 * around the whole silhouette and none between the parts.
 */
function parts(rig: Rig, p: BirdPalette, rim?: string): string {
  const fill = (colour: string) =>
    rim
      ? `fill="${rim}" stroke="${rim}" stroke-width="1.5" stroke-linejoin="round"`
      : `fill="${colour}"`;
  const line = (colour: string) =>
    `fill="none" stroke-linecap="round" stroke-linejoin="round" ` +
    (rim ? `stroke="${rim}" stroke-width="2.4"` : `stroke="${colour}" stroke-width="1.2"`);

  const flying = rig.wing === "up" || rig.wing === "down";
  const legs = rig.legs === "none" ? "" : `<path d="${LEGS[rig.legs]}" ${line(p.beak)}/>`;
  const eye = rim
    ? ""
    : rig.eye === "open"
      ? `<circle cx="9.9" cy="8.5" r="1" fill="${p.eye}"/>`
      : `<path d="M8.8 8.9q1.1.9 2.2 0" fill="none" stroke="${p.eye}" stroke-width=".7" stroke-linecap="round"/>`;

  return (
    `<g transform="translate(0 ${rig.dy})">` +
    // Standing legs stay planted while the body tips; tucked legs go with it.
    (flying || rig.legs === "tucked" ? "" : legs) +
    `<g transform="rotate(${rig.body} ${HIP})">` +
    (flying ? `<path d="${FAR_WINGS[rig.wing as "up" | "down"]}" ${fill(p.dark)}/>` : "") +
    (flying || rig.legs === "tucked" ? legs : "") +
    `<path d="${TAIL}" ${fill(p.dark)}/>` +
    `<path d="${TORSO}" ${fill(p.dark)}/>` +
    `<g transform="translate(${rig.tuck} ${rig.tuck}) rotate(${rig.head} ${NECK})">` +
    `<path d="${BIB}" ${fill(p.dark)}/>` +
    `<path d="${BEAK}" ${fill(p.beak)}/>` +
    `<circle cx="11.5" cy="9.5" r="5" ${fill(p.dark)}/>` +
    eye +
    `</g>` +
    `<path d="${WINGS[rig.wing]}" ${fill(p.wing)}/>` +
    `</g></g>`
  );
}

/** One frame of a bird as an SVG string. `scale` 1 is 40x32 CSS pixels. */
export function birdSvg(pose: BirdPose, frame: number, palette: BirdPalette, scale = 1): string {
  const frames = RIGS[pose];
  const rig: Rig = { ...BASE, ...frames[frame % frames.length] };
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${BIRD_WIDTH} ${BIRD_HEIGHT}" ` +
    `width="${BIRD_WIDTH * scale}" height="${BIRD_HEIGHT * scale}" overflow="visible">` +
    parts(rig, palette, palette.rim) +
    parts(rig, palette) +
    icon(rig.icon) +
    `</svg>`
  );
}
