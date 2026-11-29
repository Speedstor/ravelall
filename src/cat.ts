// Cat sprites, drawn as vector shapes in the same flat style as the crows.
// Each sprite is a 48x36 box, the cat faces left and stands on the bottom
// edge. Mirror it to face right.

export type CatPose = "sit" | "alert" | "walk" | "sleep" | "play" | "drag" | "spread";

/** How many frames each pose has. */
export const CAT_FRAMES: Record<CatPose, number> = {
  sit: 2, // second frame is a blink
  alert: 2, // sitting up, eyes wide, tail tip flicking: the user clicked it
  walk: 2,
  sleep: 2,
  play: 2,
  drag: 2, // held up by the pointer
  spread: 2, // thrown: belly out, all four legs wide, gliding down
};

export const CAT_WIDTH = 48;
export const CAT_HEIGHT = 36;

const FUR = "#e6dfd3";
const SHADE = "#b5ab9c"; // far legs, tail, inner ear
const INK = "#23232b"; // eyes
const NOSE = "#e2939b";

const limb = (d: string, colour: string, width = 3.4) =>
  `<path d="${d}" fill="none" stroke="${colour}" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round"/>`;

/** Head with ears and face, centred on (x, y). */
function head(x: number, y: number, eye: "open" | "closed" | "wide" = "open"): string {
  const eyes =
    eye === "closed"
      ? `<path d="M-4.6 .2q1.3 1.1 2.6 0" fill="none" stroke="${INK}" stroke-width=".8" stroke-linecap="round"/>`
      : `<circle cx="-3.2" cy="-.2" r="${eye === "wide" ? 1.5 : 1.1}" fill="${INK}"/>`;
  return (
    `<g transform="translate(${x} ${y})">` +
    `<path d="M-6.4 -2.5L-5.6 -9.6L-.8 -5.6Z" fill="${FUR}"/>` +
    `<path d="M.6 -5.8L5 -9.8L6.4 -2.8Z" fill="${FUR}"/>` +
    `<path d="M1.9 -5.6L4.6 -8L5.4 -4Z" fill="${SHADE}"/>` +
    `<ellipse rx="7.2" ry="6.2" fill="${FUR}"/>` +
    eyes +
    `<circle cx="-6.9" cy="1.4" r=".9" fill="${NOSE}"/>` +
    `</g>`
  );
}

function sit(frame: number, alert = false): string {
  const tail = !alert
    ? "M36 32.5C43 34 46 28 42.5 23.5"
    : frame === 0
      ? "M36 32.5C43 34 46.5 27 44 20.5"
      : "M36 32.5C43 34 45 27 41 21";
  return (
    limb(tail, SHADE, 3) +
    `<path d="M15.5 34.5C13 27 15 18 22 15.5C30 13 39 20 39 28C39 32 37 34.5 34 34.5Z" fill="${FUR}"/>` +
    // Thin lines mark the front leg and the haunch on the one-colour body.
    limb("M21 25V33.5", SHADE, 1) +
    limb("M29.5 34C26.5 29.5 29.5 24.5 35 24", SHADE, 1) +
    (alert ? head(16.5, 11.3, "wide") : head(16.5, 12.5, frame === 1 ? "closed" : "open"))
  );
}

function walk(frame: number): string {
  // Legs swap between the two frames; the far pair is drawn in shade.
  const near = frame === 0 ? ["M16 25L13.5 33.5", "M35 25L37.5 33.5"] : ["M16 25L18 33.5", "M35 25L33 33.5"];
  const far = frame === 0 ? ["M19.5 25L21.5 33.5", "M32 25L30 33.5"] : ["M19.5 25L17 33.5", "M32 25L34.5 33.5"];
  return (
    limb(frame === 0 ? "M38 19C43.5 18 45.5 12 43 7" : "M38 19C44 18.5 46.5 13 45 8", SHADE, 3) +
    far.map((d) => limb(d, SHADE, 3.2)).join("") +
    `<rect x="11.5" y="15.5" width="28" height="12" rx="6" fill="${FUR}"/>` +
    near.map((d) => limb(d, FUR)).join("") +
    head(10.5, frame === 0 ? 14.5 : 15.2)
  );
}

function sleep(frame: number): string {
  const rise = frame === 1 ? 0.8 : 0;
  return (
    `<ellipse cx="27" cy="${27.6 - rise / 2}" rx="14.5" ry="${7 + rise / 2}" fill="${FUR}"/>` +
    // Tail wrapped round to the front.
    limb("M40 31C36 34.5 24 34.5 17 32.5", SHADE, 3) +
    head(13, 27.5, "closed")
  );
}

function play(frame: number): string {
  // Play bow: chest down, rear up, tail flicking.
  return (
    limb(frame === 0 ? "M37 14C42 11 42 5 38.5 2" : "M37 14C43 13 46 8 45 3", SHADE, 3) +
    limb("M31 20L32.5 33.5", SHADE, 3.2) +
    limb("M17 28.5L8 32.5", SHADE, 3.2) +
    `<path d="M12.5 24C16 17 28 10 35.5 11.5C40.5 12.5 41.5 18 39 21.5C34 26.5 22 31 16 30.5C12.5 30 11.5 27 12.5 24Z" fill="${FUR}"/>` +
    limb("M35 20L37 33.5", FUR) +
    limb(frame === 0 ? "M15 29L5.5 33.5" : "M15 29L6 29.5", FUR) +
    head(12.5, frame === 0 ? 22.5 : 21.5, "wide")
  );
}

function drag(frame: number): string {
  // Held by the scruff: body hangs, legs and tail dangle. The frames sway.
  const sway = frame === 0 ? -5 : 5;
  return (
    `<g transform="rotate(${sway} 22 4)">` +
    limb("M28 28C30 32 34 33 35 29.5", SHADE, 3) +
    limb("M25 16L20 21", SHADE, 3.2) +
    limb("M27 26L23.5 32", SHADE, 3.2) +
    `<path d="M17 9C22 5 30 8 31.5 16C33 23 31 30 27 31C22 32 19 26 18.5 19C18 15 16 12 17 9Z" fill="${FUR}"/>` +
    limb("M21.5 15L16 19.5", FUR) +
    limb("M23.5 27L19.5 32.5", FUR) +
    head(17, 9.5, "wide") +
    `</g>`
  );
}

function spread(frame: number): string {
  // Seen from the front, falling: legs flung out to the corners, tail
  // trailing. The frames paddle the paws.
  const d = frame === 0 ? 0 : 1.6;
  const eye = (x: number) => `<circle cx="${x}" cy="-.4" r="1.5" fill="${INK}"/>`;
  return (
    limb(frame === 0 ? "M24 27C24 32 28 35 31.5 32" : "M24 27C24 32 21 35 17 32.5", SHADE, 3) +
    limb(`M19.5 15L${8.5 + d} ${9 - d}`, FUR) +
    limb(`M28.5 15L${39.5 - d} ${9 - d}`, FUR) +
    limb(`M20 25L${10 + d} ${32.5 + d / 2}`, FUR) +
    limb(`M28 25L${38 - d} ${32.5 + d / 2}`, FUR) +
    `<ellipse cx="24" cy="20.5" rx="7.6" ry="9" fill="${FUR}"/>` +
    limb("M21.5 20.5Q24 23.5 26.5 20.5", SHADE, 1) + // belly
    `<g transform="translate(24 10.5)">` +
    `<path d="M-6.4 -2.5L-5.6 -9.6L-.8 -5.6Z" fill="${FUR}"/>` +
    `<path d="M.8 -5.6L5.6 -9.6L6.4 -2.5Z" fill="${FUR}"/>` +
    `<path d="M-5 -4.2L-4.8 -7.8L-2.4 -5.6Z" fill="${SHADE}"/>` +
    `<path d="M2.4 -5.6L4.8 -7.8L5 -4.2Z" fill="${SHADE}"/>` +
    `<ellipse rx="7.2" ry="6.2" fill="${FUR}"/>` +
    eye(-3.1) +
    eye(3.1) +
    `<circle cx="0" cy="2" r=".9" fill="${NOSE}"/>` +
    `</g>`
  );
}

const DRAW: Record<CatPose, (frame: number) => string> = {
  sit,
  alert: (frame) => sit(frame, true),
  walk,
  sleep,
  play,
  drag,
  spread,
};

/** One frame of the cat as an SVG string. `scale` 1 is 48x36 CSS pixels. */
export function catSvg(pose: CatPose, frame: number, scale = 1): string {
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${CAT_WIDTH} ${CAT_HEIGHT}" ` +
    `width="${CAT_WIDTH * scale}" height="${CAT_HEIGHT * scale}" overflow="visible">` +
    DRAW[pose](frame % CAT_FRAMES[pose]) +
    `</svg>`
  );
}
