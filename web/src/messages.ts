// SPDX-License-Identifier: AGPL-3.0-only

/** What the page and the slicing worker say to each other, and how to read it. */

export type Request =
  | { type: 'open'; id: number; name: string; bytes: ArrayBuffer; layerHeight: number }
  | { type: 'slice'; id: number; layerHeight: number };

export interface Sliced {
  /** The number of the request that opened the model, so that a new model can be told from a new layer height. */
  model: number;
  name: string;
  layerHeight: number;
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
  | { type: 'sliced'; id: number; result: Sliced }
  | { type: 'failed'; id: number; message: string }
  /** The engine can no longer be used. */
  | { type: 'crashed'; reason: string };
