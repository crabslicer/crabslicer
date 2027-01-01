// SPDX-License-Identifier: AGPL-3.0-only

// The crab on the front page: a model drops in, the crab slices it, and a printer builds it up again.
//
// Everything is drawn from the time alone, so any moment can be drawn without those before it. Lengths are in units of
// the scene, with the ground at 0 and up being negative, as on the canvas.

const canvas = document.getElementById('crab');
const stage = canvas.parentElement;
const ground = document.getElementById('ground');
const pause = document.getElementById('crab-pause');
const ctx = canvas.getContext('2d');

// Small helpers

const clamp = (v, low = 0, high = 1) => Math.min(high, Math.max(low, v));
const mix = (a, b, w) => a + (b - a) * w;

/** How far `t` has come from `start` to `end`, with a soft start and stop. */
const ramp = (t, start, end) => {
  const w = clamp((t - start) / (end - start));

  return w * w * (3 - 2 * w);
};

/** Goes to 1 and back to 0 between two times, as something thrown does. */
const arc = (t, start, end) => {
  const w = clamp((t - start) / (end - start));

  return 4 * w * (1 - w);
};

/** A number from 0 to 1 that looks random, and is always the same for the same `n`. */
const noise = (n) => {
  const v = Math.sin(n * 127.1) * 43758.5453;

  return v - Math.floor(v);
};

// The models: outlines with up being positive, 99 high

/** How big the small crab is beside the logo. Its outline is drawn at half the logo's size. */
const SMALL = 0.37;

const LAYERS = 9;
const LAYER = 11;

const mirrored = (half) => [...half, ...half.map(([x, y]) => [-x, y]).reverse()];
const both = (outline) => [outline, outline.map(([x, y]) => [-x, y])];

const circle = (x, y, r, from = 0, to = Math.PI * 2) =>
  Array.from({ length: 25 }, (_, i) => {
    const a = mix(from, to, i / 24);

    return [x + Math.cos(a) * r, y + Math.sin(a) * r];
  });

const vase = [
  mirrored([[24, 0], [34, 12], [40, 28], [40, 42], [33, 56], [22, 68], [17, 78], [19, 88], [29, 99]]),
];

const boat = [
  [[-50, 46], [-38, 0], [36, 0], [50, 24], [60, 54], [36, 46]],
  [[-32, 40], [-22, 40], [-22, 78], [-32, 78]],
  [[10, 40], [20, 40], [17, 78], [7, 78]],
  [[-40, 77.5], [25, 77.5], [22, 87.5], [-37, 87.5]],
  [[-28, 87], [-12, 87], [-12, 99], [-28, 99]],
];

const rocket = [
  mirrored([[13, 0], [10, 10], [19, 22], [24, 42], [22, 62], [14, 82], [0, 99]]),
  ...both([[18, 48], [44, 20], [44, 0], [16, 16]]),
];

const smallCrab = [
  ...both([[41, 78], ...circle(41, 78, 19, 2.6, 7.7)]),
  ...both([[30, 34], [38, 40], [49, 62], [40, 64]]),
  ...both([[16, 14], [26, 14], [36, 0], [28, 0]]),
  ...both(circle(10, 69, 8)),
  mirrored([[14, 55], [14, 64], [7, 64], [7, 55]]),
  mirrored([[24, 7], [34, 17], [38, 28], [34, 42], [23, 57]]),
];

/** Where a level line is inside the outlines, as pairs of a start and an end. This slicer has no infill. */
const cut = (outlines, y) => {
  const spans = [];

  for (const outline of outlines) {
    const hits = [];

    outline.forEach(([x1, y1], i) => {
      const [x2, y2] = outline[(i + 1) % outline.length];

      if (y1 > y !== y2 > y) hits.push(x1 + ((y - y1) / (y2 - y1)) * (x2 - x1));
    });

    hits.sort((a, b) => a - b);

    for (let i = 0; i + 1 < hits.length; i += 2) spans.push([hits[i], hits[i + 1]]);
  }

  const joined = [];

  for (const [from, to] of spans.sort((a, b) => a[0] - b[0])) {
    const last = joined.at(-1);

    if (last && from <= last[1]) last[1] = Math.max(last[1], to);
    else joined.push([from, to]);
  }

  return joined;
};

/** A model, and how big it is beside the others. One that is alive walks away by itself once it is printed. */
const model = (outlines, size = 1, alive = false) => {
  const path = new Path2D();

  for (const outline of outlines) {
    // One direction for all, so that none cuts a hole in another.
    const area = outline.reduce((sum, [x, y], i) => {
      const [nextX, nextY] = outline[(i + 1) % outline.length];

      return sum + x * nextY - nextX * y;
    }, 0);

    const points = area < 0 ? [...outline].reverse() : outline;

    points.forEach(([x, y], i) => (i ? path.lineTo(x, -y) : path.moveTo(x, -y)));
    path.closePath();
  }

  const layers = Array.from({ length: LAYERS }, (_, i) => cut(outlines, (i + 0.5) * LAYER));

  return { path, layers, size, alive };
};

const models = [model(boat), model(vase), model(rocket), model(smallCrab, SMALL * 2, true)];

// What happens when, in seconds from the start of a round

const FALL = 0.4;
const LAND = 0.85;
const CUT = 1.9;
const CUT_TIME = 0.16;
const FLING = 3.6;
const BEAT = 0.46;
const RELEASE = 0.18;
const FLIGHT = 0.6;
const PRINT = 0.42;

const launch = (layer) => FLING + layer * BEAT + RELEASE;
const printing = (layer) => launch(layer) + FLIGHT;

const DONE = printing(LAYERS - 1) + PRINT;
const LIFT = DONE + 0.5;
const TOSS = DONE + 2.1;
const WAKE = DONE + 0.5;
const ESCAPE = DONE + 1.3;

const RUN = 340;
/** When the small crab has left the page, at the left. */
const arrival = () => ESCAPE + 0.4 + (place.atPrinter + 30 + place.left / place.scale + 80) / RUN;
const length = (round) => (models[round % models.length].alive ? arrival() + 0.6 : TOSS + 1.5);

// Where things are. `measure` sets these.

const SIZE = 0.55;
const BED = 24;
const FUNNEL = -212;

const place = { scale: 1, left: 0, ground: 0, width: 0, height: 0, drop: 0, printer: 0, atModel: 0, atPrinter: 0, home: 0 };

const measure = () => {
  const outer = stage.getBoundingClientRect();
  const floor = ground.getBoundingClientRect();
  const page = document.documentElement.clientWidth;
  const ratio = Math.min(2, window.devicePixelRatio || 1);

  place.scale = clamp(floor.width / 545, 0.5, 1);
  place.left = floor.left;
  place.ground = floor.top - outer.top;
  place.width = page;
  place.height = place.ground;

  const width = floor.width / place.scale;
  place.printer = width - 96;
  place.drop = place.printer - Math.min(430, width - 156);
  place.atModel = place.drop + 124;
  place.atPrinter = place.printer - 152;
  place.home = mix(place.atModel, place.atPrinter, 0.6);

  canvas.style.left = `${-outer.left}px`;
  canvas.style.width = `${page}px`;
  canvas.style.height = `${place.height}px`;
  canvas.width = Math.round(page * ratio);
  canvas.height = Math.round(place.height * ratio);
};

// Drawing

const ORANGE = '#e2562c';
const DARK_ORANGE = '#b83c1a';
const SHELL = ['#cf4822', '#e2562c', '#ee6a37', '#f77f45', '#ff9a5c'];
const MODEL = '#8a96ab';
const METAL = '#3a4252';
const METAL_DARK = '#262b35';
const METAL_LIGHT = '#aab4c5';

const printColor = (layer) => SHELL[Math.min(SHELL.length - 1, Math.floor((layer / LAYERS) * SHELL.length))];

const bar = (x, y, width, height, radius, color) => {
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.roundRect(x, y, width, height, radius);
  ctx.fill();
};

const line = (points, width, color) => {
  ctx.strokeStyle = color;
  ctx.lineWidth = width;
  ctx.lineCap = ctx.lineJoin = 'round';
  ctx.beginPath();
  points.forEach(([x, y], i) => (i ? ctx.lineTo(x, y) : ctx.moveTo(x, y)));
  ctx.stroke();
};

/** Draws with its own origin, turn and size. */
const at = (x, y, turn, sizeX, sizeY, draw) => {
  ctx.save();
  ctx.translate(x, y);
  ctx.rotate(turn);
  ctx.scale(sizeX, sizeY);
  draw();
  ctx.restore();
};

/** One layer cut out of a model, with its middle at the origin. */
const drawSlice = (shape, layer) => {
  ctx.save();
  ctx.beginPath();
  ctx.rect(-80, -LAYER / 2 - 0.3, 160, LAYER + 0.6);
  ctx.clip();
  ctx.translate(0, (layer + 0.5) * LAYER);
  ctx.fillStyle = MODEL;
  ctx.fill(shape.path);
  ctx.restore();
};

/** The printed layers from the bottom, the last of them only as far as the nozzle has come. */
const drawPrint = (shape, count, nozzle, rightwards) => {
  shape.layers.forEach((spans, layer) => {
    if (layer >= count) return;

    for (let [from, to] of spans) {
      if (layer === count - 1 && nozzle !== undefined) {
        if (rightwards) to = Math.min(to, nozzle);
        else from = Math.max(from, nozzle);
      }

      if (to - from > 1) bar(from, -(layer + 1) * LAYER + 0.5, to - from, LAYER - 1, LAYER / 2, printColor(layer));
    }
  });
};

/** A claw: a disc with a slice taken out, which is how far it is open. */
const drawClaw = ({ x, y, turn, open }) => {
  const half = Math.max(0.03, open);

  ctx.fillStyle = ORANGE;
  ctx.beginPath();
  ctx.moveTo(x + Math.cos(turn) * 2, y + Math.sin(turn) * 2);
  ctx.arc(x, y, 38, turn + half, turn - half + Math.PI * 2);
  ctx.closePath();
  ctx.fill();
};

const LEGS = [
  [[-66, -62], [-94, -66], [-110, -48]],
  [[-62, -44], [-86, -40], [-96, -20]],
  [[-40, -21.5], [-62, -16], [-68, 0]],
];

const SHELL_BARS = [[96, -30], [136, -51], [152, -72], [132, -93], [92, -114]];

const REST = { x: -82, y: -156, turn: -1.1, open: 0.6 };

/** The crab of the logo, in the logo's own units, with its feet at the origin. The right claw is given mirrored. */
const drawCrab = ({ walked, speed, left, right, look, wide, lid }) => {
  const stride = clamp(speed / 120);

  for (const side of [1, -1]) {
    LEGS.forEach(([hip, knee, foot], i) => {
      const phase = walked / 13 + i * 2.1 + (side > 0 ? 0 : 1.6);
      const reach = Math.sin(phase) * 13 * stride;
      const lift = Math.max(0, Math.cos(phase)) * 15 * stride;

      const points = [hip, [knee[0] + reach * 0.4, knee[1] - lift * 0.7], [foot[0] + reach, foot[1] - lift]];

      line(points.map(([x, y]) => [x * side, y]), 11, DARK_ORANGE);
    });
  }

  for (const [side, claw] of [[1, left], [-1, right]]) {
    at(0, 0, 0, side, 1, () => {
      ctx.strokeStyle = ORANGE;
      ctx.lineWidth = 13;
      ctx.lineCap = 'round';
      ctx.beginPath();
      ctx.moveTo(-62, -86);
      ctx.quadraticCurveTo(mix(-62, claw.x, 0.5) - 26, mix(-86, claw.y, 0.4) + 12, claw.x, claw.y);
      ctx.stroke();
    });
  }

  for (const side of [-1, 1]) {
    line([[20 * side, -108], [20 * side, -130]], 9, ORANGE);

    const r = 13 * wide;
    ctx.fillStyle = '#fff';
    ctx.strokeStyle = ORANGE;
    ctx.lineWidth = 5;

    const eye = new Path2D();
    eye.arc(20 * side, -138, r, 0, Math.PI * 2);
    ctx.fill(eye);

    ctx.save();
    ctx.clip(eye);
    ctx.fillStyle = '#2a1712';
    ctx.beginPath();
    ctx.arc(20 * side + look[0] * 6, -138 + look[1] * 6, 6, 0, Math.PI * 2);
    ctx.fill();
    ctx.fillStyle = ORANGE;
    ctx.fillRect(20 * side - r, -138 - r, r * 2, r * 2 * lid);
    ctx.restore();

    ctx.stroke(eye);
  }

  SHELL_BARS.forEach(([width, y], i) => bar(-width / 2, y, width, 17, 8.5, SHELL[i]));

  drawClaw(left);
  at(0, 0, 0, -1, 1, () => drawClaw(right));
};

/** A printer, with its feet at the origin. */
const drawPrinter = (beam, nozzle, gulp, share) => {
  bar(-84, FUNNEL + 34, 12, -FUNNEL - 40, 4, METAL);
  bar(72, FUNNEL + 34, 12, -FUNNEL - 40, 4, METAL);
  bar(-90, FUNNEL + 28, 180, 14, 5, METAL_DARK);

  // The funnel that the layers go into
  at(0, FUNNEL + 30, 0, 1 + gulp * 0.16, 1 - gulp * 0.22, () => {
    ctx.fillStyle = METAL;
    ctx.beginPath();
    ctx.moveTo(-36, -28);
    ctx.lineTo(36, -28);
    ctx.lineTo(12, 0);
    ctx.lineTo(-12, 0);
    ctx.fill();
    bar(-41, -33, 82, 8, 4, METAL_LIGHT);
  });

  // The filament, down to the nozzle
  ctx.strokeStyle = SHELL[4];
  ctx.lineWidth = 3;
  ctx.beginPath();
  ctx.moveTo(0, FUNNEL + 42);
  ctx.bezierCurveTo(0, mix(FUNNEL + 42, beam, 0.6), nozzle, mix(FUNNEL + 42, beam, 0.3), nozzle, beam - 20);
  ctx.stroke();

  bar(-88, beam - 13, 176, 7, 3, METAL_LIGHT);
  bar(nozzle - 13, beam - 24, 26, 20, 4, METAL_DARK);

  ctx.fillStyle = METAL_LIGHT;
  ctx.beginPath();
  ctx.moveTo(nozzle - 6, beam - 5);
  ctx.lineTo(nozzle + 6, beam - 5);
  ctx.lineTo(nozzle + 2, beam);
  ctx.lineTo(nozzle - 2, beam);
  ctx.fill();

  // The bed, and the base with how far the print has come
  bar(-70, -BED, 140, 5, 2, METAL_LIGHT);
  bar(-92, -BED + 5, 184, BED - 5, 5, METAL_DARK);
  bar(-34, -12, 68, 5, 2.5, '#566074');

  if (share > 0) bar(-34, -12, Math.max(5, 68 * share), 5, 2.5, SHELL[4]);
};

const drawHeart = (size) => {
  ctx.fillStyle = ORANGE;
  ctx.beginPath();
  ctx.moveTo(0, size);
  ctx.bezierCurveTo(-size * 1.8, -size * 0.3, -size * 0.8, -size * 1.4, 0, -size * 0.45);
  ctx.bezierCurveTo(size * 0.8, -size * 1.4, size * 1.8, -size * 0.3, 0, size);
  ctx.fill();
};

// The story

const pointer = { x: 0, y: 0, moved: -100 };
let poked = -100;

const crabAt = (t, alive) => {
  let x = mix(place.home, place.atModel, ramp(t, 1.2, 1.75));
  x = mix(x, place.atPrinter, ramp(t, launch(LAYERS - 1) + 0.2, launch(LAYERS - 1) + 0.9));

  return mix(x, place.home, alive ? ramp(t, ESCAPE + 1.4, ESCAPE + 2.2) : ramp(t, TOSS + 0.7, TOSS + 1.2));
};

/** Moves a claw towards another pose. */
const reach = (claw, to, w) => {
  for (const key of ['x', 'y', 'turn', 'open']) claw[key] = mix(claw[key], to[key], w);
};

const drawModel = (shape, t) => {
  const fallen = clamp((t - FALL) / (LAND - FALL));
  if (fallen === 0) return;

  // It falls from above the page's top.
  const height = (1 - fallen * fallen) * (place.ground / place.scale + 120);
  const squash = arc(t, LAND, LAND + 0.22) * 0.14;

  at(place.drop, -height, 0, shape.size * (1 + squash), shape.size * (1 - squash), () => {
    for (let layer = 0; layer < LAYERS; layer++) {
      if (t >= launch(layer)) continue;

      // The cuts go from the top down, and each opens a gap below what it cut off.
      let y = (layer + 0.5) * LAYER;

      for (let below = 1; below <= layer; below++) {
        y += 3.5 * ramp(t, CUT + (LAYERS - below) * CUT_TIME, CUT + (LAYERS - below) * CUT_TIME + 0.12);
      }

      // The rest drops when the lowest layer is pulled out.
      for (let gone = 0; gone < layer; gone++) {
        const w = clamp((t - launch(gone)) / 0.15);
        y -= w * w * (LAYER + 3.5);
      }

      at(0, -y, 0, 1, 1, () => drawSlice(shape, layer));
    }
  });
};

const drawFlying = (shape, t) => {
  for (let layer = 0; layer < LAYERS; layer++) {
    const w = (t - launch(layer)) / FLIGHT;
    if (w <= 0 || w >= 1) continue;

    const x = mix(place.drop, place.printer, w);
    const y = mix(-LAYER / 2, FUNNEL + 4, w) - 4 * w * (1 - w) * 90;
    const size = shape.size * mix(1, 0.45, ramp(w, 0.5, 1));

    at(x, y, w * Math.PI * 2, size, size, () => drawSlice(shape, layer));
  }
};

const drawConfetti = (t) => {
  const since = t - LIFT - 0.5;
  if (since < 0 || since > 1.6) return;

  ctx.globalAlpha = clamp(3 - since * 2);

  for (let i = 0; i < 22; i++) {
    const x = place.atPrinter + (noise(i) - 0.5) * 320 * (1 - Math.exp(-since * 2.5));
    const y = -170 - (80 + noise(i + 50) * 150) * since + 240 * since * since;
    const color = [SHELL[4], ORANGE, '#d9a83c', '#3fa9bf', '#7fa061'][i % 5];

    at(x, Math.min(y, -3), since * 6 + i, 1, 1, () => bar(-6, -2, 12, 4, 2, color));
  }

  ctx.globalAlpha = 1;
};

const drawScene = (round, t, clock) => {
  const shape = models[round % models.length];
  const { alive, size } = shape;

  // The printer
  let layer = 0;
  while (layer < LAYERS && t >= printing(layer)) layer++;

  const progress = layer ? clamp((t - printing(layer - 1)) / PRINT) : 0;
  const rightwards = layer % 2 === 1;

  /** Where the nozzle ends a layer. It goes right in the first, left in the second, and so on. */
  const endOf = (i) => (i < 0 ? 0 : i % 2 === 0 ? shape.layers[i].at(-1)[1] : shape.layers[i][0][0]);

  const spans = shape.layers[Math.max(0, layer - 1)];
  const sweep = layer ? mix(rightwards ? spans[0][0] : spans.at(-1)[1], endOf(layer - 1), progress) : 0;
  const parked = ramp(t, DONE, DONE + 0.35);
  const nozzle = mix(mix(endOf(layer - 2), sweep, ramp(progress, 0, 0.15)) * size, 0, parked);

  let level = 1;
  for (let i = 1; i < LAYERS; i++) level += ramp(t, printing(i) - 0.04, printing(i) + 0.03);

  const back = ramp(t, length(round) - 0.6, length(round));
  const beam = mix(mix(-BED - level * LAYER * size, -165, parked), -BED - LAYER, back);

  let gulp = 0;
  for (let i = 0; i < LAYERS; i++) gulp += arc(t, printing(i) - 0.04, printing(i) + 0.2);

  at(place.printer, 0, 0, 1, 1, () => drawPrinter(beam, nozzle, gulp, t < DONE + 1 ? (layer - 1 + progress) / LAYERS : 0));

  // The crab
  const x = crabAt(t, alive);
  const speed = Math.abs(crabAt(t + 0.02, alive) - crabAt(t - 0.02, alive)) / 0.04;
  const cheer = alive ? 0 : ramp(t, LIFT + 0.4, LIFT + 0.5) * (1 - ramp(t, TOSS - 0.2, TOSS));

  const hop =
    arc(t, LAND + 0.03, LAND + 0.33) * 26 +
    (alive ? arc(t, ESCAPE + 0.35, ESCAPE + 0.95) * 92 : 0) +
    Math.abs(Math.sin((t - LIFT) * 9)) * 14 * cheer +
    arc(clock, poked, poked + 0.45) * 44;

  const left = { ...REST, y: REST.y + Math.sin(clock * 2.2) * 3 };
  const right = { ...REST, y: REST.y + Math.sin(clock * 2.2 + 1) * 3 };
  const inCrab = (worldX, worldY) => ({ x: (worldX - x) / SIZE, y: (worldY + hop) / SIZE });

  // A snap now and then, and when poked
  const snap = Math.max(arc((clock * 1.1) % 5, 0, 0.25), arc((clock * 1.1) % 5, 0.3, 0.55), arc(clock, poked, poked + 0.2));
  left.open *= 1 - snap;
  right.open *= 1 - snap;

  // Cutting, from the top down
  const cuts = clamp((t - CUT) / CUT_TIME, 0, LAYERS);
  const cutting = ramp(t, CUT - 0.25, CUT) * (1 - ramp(t, CUT + LAYERS * CUT_TIME, CUT + LAYERS * CUT_TIME + 0.2));

  reach(left, {
    ...inCrab(place.drop + 52 * size, -(LAYERS - cuts) * LAYER * size - 12),
    turn: -Math.PI,
    open: 0.08 + 0.55 * Math.abs(Math.cos(cuts * Math.PI)),
  }, cutting);

  // Pulling the lowest layer out, and flinging it over the head
  const flinging = ramp(t, FLING - 0.2, FLING) * (1 - ramp(t, launch(LAYERS - 1) + 0.15, launch(LAYERS - 1) + 0.4));
  const beat = ((((t - FLING) % BEAT) + BEAT) % BEAT) / BEAT;
  const swing = ramp(beat, 0.3, 0.55) * (1 - ramp(beat, 0.7, 1));
  const low = inCrab(place.drop + 58, -14);

  reach(left, {
    x: mix(low.x, -46, swing),
    y: mix(low.y, -196, swing) - arc(swing, 0, 1) * 10,
    turn: mix(-Math.PI, -0.9, swing),
    open: mix(0.16, 0.7, swing),
  }, flinging);

  // Holding the finished print up, and throwing it away
  const holding = alive ? 0 : ramp(t, DONE + 0.2, LIFT) * (1 - ramp(t, TOSS + 0.05, TOSS + 0.4));
  const up = ramp(t, LIFT, LIFT + 0.4);
  const overhead = -118;
  const held = { x: -40, y: -186, turn: -Math.PI / 2, open: 0.35 };
  const bed = inCrab(place.printer - 84, -BED - 24);

  // The right claw takes the print from the bed, and the left one joins in above.
  const grab = { x: -bed.x, y: bed.y, turn: -Math.PI, open: 0.5 };
  reach(grab, held, up);

  reach(left, held, holding * up);
  reach(right, grab, holding);

  // What the crab looks at
  let target = [place.printer, -BED - level * LAYER];

  if (t < CUT + LAYERS * CUT_TIME) target = [place.drop, t < LAND ? -400 * (1 - ramp(t, FALL, LAND)) : -40];
  else if (t < launch(LAYERS - 1)) target = swing > 0.3 ? [place.printer, -260] : [place.drop, -10];
  else if (!alive && t > LIFT) target = [x + (t > TOSS ? 60 : 0), -400];
  else if (alive && t > ESCAPE) target = [smallCrabX(t), -20];

  const waiting = t < FALL || (!alive && t > TOSS + 0.7);
  if (waiting && clock - pointer.moved < 4) target = [pointer.x, pointer.y];

  const gaze = [target[0] - x, target[1] + 78];
  const far = Math.max(40, Math.hypot(...gaze));
  const look = [gaze[0] / far, gaze[1] / far];

  const surprise = Math.max(
    arc(t, LAND - 0.05, LAND + 0.7),
    alive ? arc(t, WAKE, ESCAPE + 1.2) : 0,
    arc(clock, poked, poked + 0.7),
  );

  const blink = clock % 3.7 < 0.14 ? 1 : 0;
  const landing = arc(t, LAND + 0.33, LAND + 0.5) * 0.1 + arc(clock, poked + 0.45, poked + 0.62) * 0.12;
  const breath = Math.sin(clock * 2.6) * 0.012;

  drawModel(shape, t);

  at(x, -hop, 0, SIZE * (1 + landing - breath), SIZE * (1 - landing + breath), () =>
    drawCrab({ walked: x, speed, left, right, look, wide: 1 + surprise * 0.3, lid: blink }),
  );

  drawFlying(shape, t);

  // The print: on the bed, over the crab's head, and gone
  if (alive && t > WAKE) {
    drawSmallCrab(t, clock);

    const since = t - ESCAPE - 1;
    if (since > 0 && since < 1.1) {
      ctx.globalAlpha = clamp((1.1 - since) * 3);
      at(x, -128 - since * 34, Math.sin(since * 8) * 0.12, 1, 1, () => drawHeart(13 * ramp(since, 0, 0.2)));
      ctx.globalAlpha = 1;
    }
  } else if (layer) {
    const thrown = Math.max(0, t - TOSS);
    const printX = mix(place.printer, x, up) + thrown * 130;
    const printY = mix(-BED, overhead - hop, up) - arc(t, LIFT, LIFT + 0.4) * 24 - thrown * 1150 + thrown * thrown * 260;

    at(printX, printY, thrown * 2.4, size, size, () => drawPrint(shape, layer, progress < 1 ? sweep : undefined, rightwards));
  }

  if (!alive) drawConfetti(t);
};

const smallCrabX = (t) => {
  const jumped = mix(place.printer, place.atPrinter + 30, clamp((t - ESCAPE) / 0.4));

  return jumped - Math.max(0, t - ESCAPE - 0.4) * RUN;
};

/** The small crab wakes up on the bed, jumps down, runs off the page. */
const drawSmallCrab = (t, clock) => {
  const x = smallCrabX(t);
  const running = t > ESCAPE + 0.4;
  const awake = ramp(t, WAKE, WAKE + 0.15);

  const y = -BED * (1 - ramp(t, ESCAPE, ESCAPE + 0.4)) - arc(t, ESCAPE, ESCAPE + 0.4) * 46 - arc(t, WAKE, WAKE + 0.25) * 12;

  const wave = t > WAKE + 0.25 && t < ESCAPE ? Math.sin(clock * 22) * 0.25 : 0;
  const claw = { ...REST, turn: REST.turn + wave };

  at(x, y, 0, SMALL, SMALL, () =>
    drawCrab({ walked: x * 1.5, speed: running ? RUN : 0, left: claw, right: claw, look: [running ? -1 : -0.5, 0], wide: 1 + arc(t, WAKE, WAKE + 0.5) * 0.3, lid: 1 - awake }),
  );
};

// Running

let round = 0;
let time = 0;
// It starts after the first blink, so that a still picture has open eyes.
let clock = 1;
let last;
let frame = 0;
let visible = true;
let stopped = matchMedia('(prefers-reduced-motion: reduce)').matches;

const draw = () => {
  const ratio = canvas.width / place.width;

  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, canvas.width, canvas.height);

  const scale = ratio * place.scale;
  ctx.setTransform(scale, 0, 0, scale, place.left * ratio, place.ground * ratio);

  drawScene(round, time, clock);
};

const tick = (now) => {
  // After a pause, or in a slow browser, the story goes on from where it was.
  const passed = Math.min(0.05, (now - (last ?? now)) / 1000);
  last = now;
  time += passed;
  clock += passed;

  if (time >= length(round)) {
    time = 0;
    round++;
  }

  draw();
  frame = requestAnimationFrame(tick);
};

const update = () => {
  cancelAnimationFrame(frame);
  last = undefined;
  pause.textContent = stopped ? 'Play the crab' : 'Pause the crab';

  if (visible && !stopped) frame = requestAnimationFrame(tick);
};

const inScene = (event) => {
  const floor = ground.getBoundingClientRect();

  return [(event.clientX - floor.left) / place.scale, (event.clientY - floor.top) / place.scale];
};

const onCrab = (event) => {
  const [x, y] = inScene(event);

  return !stopped && Math.abs(x - crabAt(time, models[round % models.length].alive)) < 62 && y < 0 && y > -115;
};

stage.addEventListener('pointermove', (event) => {
  [pointer.x, pointer.y] = inScene(event);
  pointer.moved = clock;
  stage.style.cursor = onCrab(event) ? 'pointer' : '';
});

stage.addEventListener('click', (event) => {
  if (onCrab(event) && !event.target.closest('a, button, input')) poked = clock;
});

pause.addEventListener('click', () => {
  stopped = !stopped;
  update();
});

new IntersectionObserver(([entry]) => {
  visible = entry.isIntersecting;
  update();
}).observe(canvas);

new ResizeObserver(() => {
  measure();
  draw();
}).observe(stage);

measure();

// Who wants no motion gets a still picture, from the middle of the print.
if (stopped) time = launch(5) + 0.3;

draw();
pause.hidden = false;
update();
