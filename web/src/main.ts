// SPDX-License-Identifier: AGPL-3.0-only

import './style.css';

import frogLegs from '../../tests/data/frog_legs.obj?url';
import idler from '../../tests/data/extruder_idler.obj?url';
import slopingHole from '../../tests/data/sloping_hole.obj?url';

import { outlineArea, outlinesOf, type Sliced } from './messages';
import { Slicer } from './slicer';
import { readTheme } from './theme';
import { View2d } from './view2d';
import { View3d } from './view3d';

const SAMPLES: Record<string, { name: string; url: string }> = {
  idler: { name: 'extruder_idler.obj', url: idler },
  frog: { name: 'frog_legs.obj', url: frogLegs },
  hole: { name: 'sloping_hole.obj', url: slopingHole },
};

function element<T extends Element>(selector: string): T {
  const found = document.querySelector<T>(selector);
  if (!found) throw new Error(`the page has no ${selector}`);

  return found;
}

const fileInput = element<HTMLInputElement>('#file');
const sampleSelect = element<HTMLSelectElement>('#sample');
const heightInput = element<HTMLInputElement>('#layer-height');
const layerSlider = element<HTMLInputElement>('#layer');
const printerForm = element<HTMLFormElement>('#printer');
const downloadButton = element<HTMLButtonElement>('#download');
const gcodeStatus = element<HTMLElement>('#gcode-status');
const status = element<HTMLElement>('#status');

let sliced: Sliced | undefined;

function start(): void {
  const view3d = new View3d(element('#view3d'), readTheme());
  const view2d = new View2d(element('#view2d'), readTheme());

  const slicer = new Slicer({
    onBusy() {
      document.body.dataset.state = 'busy';
      status.textContent = 'Slicing…';
      downloadButton.disabled = true;
      gcodeStatus.textContent = '';
    },
    onSliced(result) {
      // A new model opens cut a little above the middle; another layer height stays as far up as it was.
      const layers = result.regions.layerEnds.length;
      const isNewModel = result.model !== sliced?.model;
      const howFarUp = isNewModel || !sliced ? 0.6 : Number(layerSlider.value) / sliced.regions.layerEnds.length;
      const layer = Math.max(1, Math.round(howFarUp * layers));

      sliced = result;
      view3d.show(result, isNewModel);
      view2d.show(result);

      layerSlider.disabled = false;
      downloadButton.disabled = false;
      layerSlider.max = String(layers);
      layerSlider.value = String(layer);

      document.body.dataset.state = 'ready';
      showFacts(result);
      selectLayer(result, layer - 1);
    },
    onFailed(message) {
      document.body.dataset.state = 'failed';
      status.textContent = `Could not slice this: ${message}.`;
      downloadButton.disabled = true;
      gcodeStatus.textContent = '';
    },
    onGcode(name, text) {
      downloadButton.disabled = false;
      gcodeStatus.textContent = '';
      save(`${name.replace(/\.[^.]+$/, '')}.gcode`, text);
    },
    onGcodeFailed(message) {
      downloadButton.disabled = false;
      gcodeStatus.textContent = `No G-code: ${message}.`;
    },
  });

  let openings = 0;

  async function openFile(name: string, file: Blob): Promise<void> {
    const opening = ++openings;
    const bytes = await file.arrayBuffer();

    // Something else may have been chosen while this was read.
    if (opening === openings) slicer.open(name, bytes, Number(heightInput.value));
  }

  async function openSample(key: string): Promise<void> {
    const { name, url } = SAMPLES[key];
    const opening = ++openings;

    try {
      const response = await fetch(url);
      if (!response.ok) throw new Error(`the sample answered ${response.status}`);

      const file = await response.blob();
      if (opening === openings) await openFile(name, file);
    } catch (error) {
      if (opening !== openings) return;

      document.body.dataset.state = 'failed';
      status.textContent = `Could not load the sample: ${(error as Error).message}.`;
    }
  }

  function openUserFile(file: File): void {
    sampleSelect.value = '';
    void openFile(file.name, file);
  }

  fileInput.addEventListener('change', () => {
    const file = fileInput.files?.[0];
    if (file) openUserFile(file);

    // So that choosing the same file again, after changing it, is noticed.
    fileInput.value = '';
  });

  sampleSelect.addEventListener('change', () => void openSample(sampleSelect.value));

  heightInput.addEventListener('change', () => {
    if (heightInput.reportValidity()) slicer.slice(Number(heightInput.value));
  });

  printerForm.addEventListener('submit', (event) => {
    event.preventDefault();
    if (!sliced) return;

    const value = (selector: string) => Number(element<HTMLInputElement>(selector).value);

    downloadButton.disabled = true;
    gcodeStatus.textContent = 'Making the G-code…';
    slicer.makeGcode(sliced.layerHeight, {
      bedWidth: value('#bed-width'),
      bedDepth: value('#bed-depth'),
      nozzleTemperature: value('#nozzle-temperature'),
      bedTemperature: value('#bed-temperature'),
    });
  });

  function selectLayer(result: Sliced, layer: number): void {
    view3d.setLayer(layer);
    view2d.setLayer(layer);
    showLayer(result, layer);
  }

  layerSlider.addEventListener('input', () => {
    if (sliced) selectLayer(sliced, Number(layerSlider.value) - 1);
  });

  element('#reset').addEventListener('click', () => view3d.resetCamera());

  acceptDrops(openUserFile);

  matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => {
    view3d.setTheme(readTheme());
    view2d.setTheme(readTheme());
  });

  void openSample(sampleSelect.value || 'idler');
}

function save(name: string, text: string): void {
  const url = URL.createObjectURL(new Blob([text], { type: 'text/x.gcode' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = name;
  link.click();

  // Some browsers have not read it yet when the click returns.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

function showFacts(result: Sliced): void {
  const number = new Intl.NumberFormat('en');
  const facts: Record<string, string> = {
    '#name': result.name,
    '#size': `${result.size.map((length) => length.toFixed(1)).join(' × ')} mm`,
    '#triangles': number.format(result.triangles),
    '#layers': number.format(result.regions.layerEnds.length),
    '#outlines': number.format(result.regions.outlineEnds.length),
  };

  for (const [selector, text] of Object.entries(facts)) {
    element(selector).textContent = text;
  }

  status.textContent = `Sliced in ${number.format(Math.max(1, Math.round(result.milliseconds)))} ms, on this computer.`;
}

function showLayer(result: Sliced, layer: number): void {
  let area = 0;
  let solids = 0;
  let holes = 0;

  for (const outline of outlinesOf(result.regions, layer)) {
    const own = outlineArea(result.regions, outline);
    area += own;
    if (own >= 0) solids++;
    else holes++;
  }

  const count = (number: number, one: string) => `${number} ${one}${number === 1 ? '' : 's'}`;
  const height = ((layer + 0.5) * result.layerHeight).toFixed(2);

  element('#layer-number').textContent = `${layer + 1}`;
  element('#layer-detail').textContent =
    `cut at ${height} mm: ${count(solids, 'solid area')}, ${count(holes, 'hole')}, ${area.toFixed(1)} mm²`;
  layerSlider.setAttribute('aria-valuetext', `Layer ${layer + 1} of ${result.regions.layerEnds.length}, ${height} mm`);
}

function acceptDrops(open: (file: File) => void): void {
  const hasFiles = (event: DragEvent) => event.dataTransfer?.types.includes('Files') ?? false;

  addEventListener('dragover', (event) => {
    if (!hasFiles(event)) return;

    event.preventDefault();
    document.body.classList.add('dropping');
  });

  addEventListener('dragleave', (event) => {
    if (!event.relatedTarget) document.body.classList.remove('dropping');
  });

  addEventListener('drop', (event) => {
    if (!hasFiles(event)) return;

    event.preventDefault();
    document.body.classList.remove('dropping');

    const file = event.dataTransfer?.files[0];
    if (file) open(file);
  });
}

try {
  start();
} catch (error) {
  document.body.dataset.state = 'failed';
  status.textContent = (error as Error).message;
}
