// SPDX-License-Identifier: AGPL-3.0-only

/** Slices away from the page's own thread, so that the page keeps responding. */

import startEngine, { Model, type Outlines as EngineOutlines } from '../engine/crabslicer_web.js';
import engineUrl from '../engine/crabslicer_web_bg.wasm?url';

import type { Outlines, Request, Response } from './messages';

const engine = startEngine({ module_or_path: engineUrl });
let open: { id: number; name: string; model: Model } | undefined;

function reply(response: Response, transfer: Transferable[] = []): void {
  postMessage(response, { transfer });
}

function take(outlines: EngineOutlines): Outlines {
  const taken = {
    points: outlines.points() as Float32Array<ArrayBuffer>,
    outlineEnds: outlines.outline_ends() as Uint32Array<ArrayBuffer>,
    layerEnds: outlines.layer_ends() as Uint32Array<ArrayBuffer>,
  };
  outlines.free();

  return taken;
}

async function handle(request: Request): Promise<void> {
  await engine;

  if (request.type === 'open') {
    // The model that is open stays so if this file cannot be read.
    const model = new Model(request.name, new Uint8Array(request.bytes));
    open?.model.free();
    open = { id: request.id, name: request.name, model };
  }

  if (!open) {
    throw new Error('no model is open');
  }

  const { model } = open;

  if (request.type === 'gcode') {
    const { bedWidth, bedDepth, nozzleTemperature, bedTemperature } = request.printer;
    const text = model.gcode(request.layerHeight, bedWidth, bedDepth, nozzleTemperature, bedTemperature);
    reply({ type: 'gcode', id: request.id, name: open.name, text });
    return;
  }

  const start = performance.now();
  const layers = model.slice(request.layerHeight);
  const milliseconds = performance.now() - start;

  const result = {
    model: open.id,
    name: open.name,
    layerHeight: request.layerHeight,
    size: Array.from(model.size()) as [number, number, number],
    triangles: model.triangle_count(),
    milliseconds,
    regions: take(layers.regions()),
    surfaces: take(layers.surfaces()),
    surfaceKinds: layers.surface_kinds() as Uint8Array<ArrayBuffer>,
    walls: take(layers.walls()),
    wallKinds: layers.wall_kinds() as Uint8Array<ArrayBuffer>,
    wallWidths: layers.wall_widths() as Float32Array<ArrayBuffer>,
    infill: take(layers.infill()),
    infillKinds: layers.infill_kinds() as Uint8Array<ArrayBuffer>,
    infillWidths: layers.infill_widths() as Float32Array<ArrayBuffer>,
  };

  layers.free();
  reply({ type: 'sliced', id: request.id, result }, [
    ...[result.regions, result.surfaces, result.walls, result.infill].flatMap(({ points, outlineEnds, layerEnds }) => [
      points.buffer,
      outlineEnds.buffer,
      layerEnds.buffer,
    ]),
    result.surfaceKinds.buffer,
    result.wallKinds.buffer,
    result.wallWidths.buffer,
    result.infillKinds.buffer,
    result.infillWidths.buffer,
  ]);
}

addEventListener('message', (event: MessageEvent<Request>) => {
  const request = event.data;

  handle(request).catch((error: unknown) => {
    // The engine answers what it expects to go wrong in words; anything else is a crash, such as too little memory.
    if (typeof error === 'string') {
      reply({ type: request.type === 'gcode' ? 'gcodeFailed' : 'failed', id: request.id, message: error });
      return;
    }

    throw error;
  });
});

// A crash must reach the page, which then starts a new worker: this one's memory can no longer be trusted.
addEventListener('unhandledrejection', (event) => {
  event.preventDefault();
  reply({ type: 'crashed', reason: String(event.reason) });
});
