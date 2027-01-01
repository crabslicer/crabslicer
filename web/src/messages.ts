// SPDX-License-Identifier: AGPL-3.0-only

/** What the page and the slicing worker say to each other, and how to read it. */

export type Request =
  | { type: 'open'; id: number; name: string; bytes: ArrayBuffer; choice: Choice }
  | { type: 'slice'; id: number; choice: Choice }
  | { type: 'gcode'; id: number; choice: Choice };

/** The names of the profiles to print with. What is empty, or does not go with the rest, becomes what is usual. */
export interface Choice {
  brand: string;
  printer: string;
  process: string;
  filament: string;
}

/** What can be chosen with a choice, which has no empty names. */
export interface Choices {
  choice: Choice;
  printers: string[];
  processes: string[];
  filaments: string[];
}

/** The most important ones, in millimetres and degrees Celsius. */
export interface Settings {
  layerHeight: number;
  firstLayerHeight: number;
  nozzleTemperature: number;
  bedTemperature: number;
  firmware: string;
  /** What is not done as the profile says, each in a sentence. */
  changes: string[];
}

export interface Sliced {
  /** The number of the request that opened the model, so that a new model can be told from other settings. */
  model: number;
  name: string;
  settings: Settings;
  /** Width, depth and height in millimetres. */
  size: [number, number, number];
  triangles: number;
  milliseconds: number;
  /** The solid areas of each layer. */
  regions: Outlines;
  /** The same areas, split by what is above and below them. */
  surfaces: Outlines;
  /** For each outline of the surfaces, a number in SURFACE_KINDS. */
  surfaceKinds: Uint8Array<ArrayBuffer>;
  /** The middles of the walls' lines, from end to end. */
  walls: Outlines;
  /** For each line of the walls, a number in WALL_KINDS. */
  wallKinds: Uint8Array<ArrayBuffer>;
  /** For each line of the walls, in millimetres. */
  wallWidths: Float32Array<ArrayBuffer>;
  /** The middles of the infill's lines, from end to end. */
  infill: Outlines;
  /** For each line of the infill, a number in INFILL_KINDS. */
  infillKinds: Uint8Array<ArrayBuffer>;
  /** For each line of the infill, in millimetres. */
  infillWidths: Float32Array<ArrayBuffer>;
}

export interface Outlines {
  /** x and y in millimetres, in turn, of every outline of every layer. Holes run clockwise. */
  points: Float32Array<ArrayBuffer>;
  /** For each outline, the number of the first point after it. */
  outlineEnds: Uint32Array<ArrayBuffer>;
  /** For each layer, the number of the first outline after it. */
  layerEnds: Uint32Array<ArrayBuffer>;
}

export const SURFACE_KINDS = ['internal', 'top', 'bottom', 'bridge'] as const;
export type SurfaceKind = (typeof SURFACE_KINDS)[number];

export const WALL_KINDS = ['outer', 'inner', 'overhang'] as const;
export type WallKind = (typeof WALL_KINDS)[number];

/** Both kinds of bridge look the same here: over nothing, and over the gaps of sparse infill. */
export const INFILL_KINDS = ['sparse', 'solid', 'top', 'bottom', 'bridge', 'bridge'] as const;
export type InfillKind = (typeof INFILL_KINDS)[number];

/** The numbers of a layer's outlines. */
export function outlinesOf({ layerEnds }: Outlines, layer: number): number[] {
  const start = layer ? layerEnds[layer - 1] : 0;

  return Array.from({ length: layerEnds[layer] - start }, (_, index) => start + index);
}

/** In mm², and negative for a hole. */
export function outlineArea({ points, outlineEnds }: Outlines, outline: number): number {
  const start = outline ? outlineEnds[outline - 1] : 0;
  const end = outlineEnds[outline];
  let doubled = 0;

  for (let point = start; point < end; point++) {
    const next = point + 1 < end ? point + 1 : start;
    doubled += points[2 * point] * points[2 * next + 1] - points[2 * next] * points[2 * point + 1];
  }

  return doubled / 2;
}

export type Response =
  | { type: 'chosen'; id: number; choices: Choices }
  | { type: 'sliced'; id: number; result: Sliced }
  | { type: 'gcode'; id: number; name: string; text: string }
  | { type: 'gcodeFailed'; id: number; message: string }
  | { type: 'failed'; id: number; message: string }
  /** The engine can no longer be used. */
  | { type: 'crashed'; reason: string };
