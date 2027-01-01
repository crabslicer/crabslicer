// SPDX-License-Identifier: AGPL-3.0-only

/** Slices away from the page's own thread, so that the page keeps responding. */

import startEngine, { Model, type Outlines as EngineOutlines, type PrintSettings, Profiles } from '../engine/crabslicer_web.js';
import engineUrl from '../engine/crabslicer_web_bg.wasm?url';

import type { Choice, Choices, Outlines, Request, Response, Settings } from './messages';

/** Presets of filaments that all brands share. */
const LIBRARY = 'OrcaFilamentLibrary';

const engine = startEngine({ module_or_path: engineUrl });
let open: { id: number; name: string; model: Model } | undefined;
let profiles: { brand: string; engine: Profiles } | undefined;
let settings: { choice: Choice; engine: PrintSettings } | undefined;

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

/** Beside the page, wherever that is: this script is in a folder of its own. */
async function load(name: string): Promise<Uint8Array> {
  const response = await fetch(new URL(`../profiles/${encodeURIComponent(name)}.json`, location.href)).catch(() => undefined);
  if (!response?.ok) throw 'the profiles could not be loaded';

  return new Uint8Array(await response.arrayBuffer());
}

/** Gets the settings ready, and tells the page what goes with the choice. */
async function choose(id: number, choice: Choice): Promise<PrintSettings> {
  if (settings && JSON.stringify(settings.choice) === JSON.stringify(choice)) {
    return settings.engine;
  }

  if (profiles?.brand !== choice.brand) {
    const [library, brand] = await Promise.all([profiles ? undefined : load(LIBRARY), load(choice.brand)]);
    const next = profiles?.engine ?? new Profiles(library as Uint8Array);

    next.open(choice.brand, brand);
    profiles = { brand: choice.brand, engine: next };
  }

  const found = profiles.engine.choose(choice.printer, choice.process, choice.filament);
  const [printer, process, filament] = found.chosen();
  const choices: Choices = {
    choice: { brand: choice.brand, printer, process, filament },
    printers: found.printers(),
    processes: found.processes(),
    filaments: found.filaments(),
  };

  // Also when the settings turn out not to work, so that others can be chosen.
  reply({ type: 'chosen', id, choices });

  try {
    const next = found.settings();
    settings?.engine.free();
    settings = { choice: choices.choice, engine: next };

    return next;
  } finally {
    found.free();
  }
}

function describe(engine: PrintSettings): Settings {
  return {
    layerHeight: engine.layer_height(),
    firstLayerHeight: engine.first_layer_height(),
    nozzleTemperature: engine.nozzle_temperature(),
    bedTemperature: engine.bed_temperature(),
    firmware: engine.firmware(),
    changes: engine.changes(),
  };
}

function localTime(): Uint16Array {
  const now = new Date();

  return Uint16Array.of(
    now.getFullYear(),
    now.getMonth() + 1,
    now.getDate(),
    now.getHours(),
    now.getMinutes(),
    now.getSeconds(),
  );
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
  const chosen = await choose(request.id, request.choice);

  if (request.type === 'gcode') {
    const name = open.name.replace(/\.[^.]+$/, '');
    reply({ type: 'gcode', id: request.id, name: `${name}.gcode`, text: model.gcode(name, chosen, localTime()) });
    return;
  }

  const start = performance.now();
  const layers = model.slice(chosen);
  const milliseconds = performance.now() - start;

  const result = {
    model: open.id,
    name: open.name,
    settings: describe(chosen),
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

// One at a time, since profiles may take a while to load.
let previous = Promise.resolve();

addEventListener('message', (event: MessageEvent<Request>) => {
  const request = event.data;

  previous = previous.then(() => handle(request)).catch((error: unknown) => {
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
