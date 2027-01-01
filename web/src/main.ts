// SPDX-License-Identifier: AGPL-3.0-only

import './style.css';

import frogLegs from '../../tests/data/frog_legs.obj?url';
import idler from '../../tests/data/extruder_idler.obj?url';
import slopingHole from '../../tests/data/sloping_hole.obj?url';

import { type Choice, type Choices, outlineArea, outlinesOf, type Sliced } from './messages';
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
const layerSlider = element<HTMLInputElement>('#layer');
const profilesForm = element<HTMLFormElement>('#profiles');
const downloadButton = element<HTMLButtonElement>('#download');
const gcodeStatus = element<HTMLElement>('#gcode-status');
const status = element<HTMLElement>('#status');

const selects: Record<keyof Choice, HTMLSelectElement> = {
  brand: element('#brand'),
  printer: element('#printer'),
  process: element('#process'),
  filament: element('#filament'),
};

/** For firmware that is made for no brand in particular. */
const USUAL_BRAND = 'Custom';

/** What was chosen the last time, on this computer. */
const REMEMBERED = 'crabslicer-choice';

const FIRMWARES: Record<string, string> = {
  marlin: 'Marlin (legacy)',
  marlin2: 'Marlin 2',
  klipper: 'Klipper',
  reprapfirmware: 'RepRapFirmware',
  repetier: 'Repetier',
};

let sliced: Sliced | undefined;
let choice: Choice = { brand: USUAL_BRAND, printer: '', process: '', filament: '' };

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
    onChosen(choices) {
      choice = choices.choice;
      remember(choice);
      showChoices(choices);
    },
    onSliced(result) {
      // A new model opens cut a little above the middle; with other settings it stays as far up as it was.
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
      save(name, text);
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
    if (opening === openings) slicer.open(name, bytes, choice);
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

  profilesForm.addEventListener('change', (event) => {
    const { id, value } = event.target as HTMLSelectElement;

    // The rest of the choice may not go with it. The engine then says what does.
    choice = { ...choice, [id]: value };
    slicer.slice(choice);
  });

  downloadButton.addEventListener('click', () => {
    downloadButton.disabled = true;
    gcodeStatus.textContent = 'Making the G-code…';
    slicer.makeGcode(choice);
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

  void showBrands().then(() => openSample(sampleSelect.value || 'idler'));
}

async function showBrands(): Promise<void> {
  try {
    const response = await fetch('profiles/index.json');
    if (!response.ok) throw new Error(`they answered ${response.status}`);

    const brands = (await response.json()) as { id: string; name: string }[];
    const remembered = recall();
    if (remembered && brands.some(({ id }) => id === remembered.brand)) choice = remembered;

    fill(selects.brand, brands.map(({ id, name }) => [id, name]), choice.brand);
  } catch (error) {
    // The model then says that there are no profiles for it.
    console.error('The brands could not be loaded:', error);
  }
}

function showChoices({ choice, printers, processes, filaments }: Choices): void {
  selects.brand.value = choice.brand;
  fill(selects.printer, sorted(printers.map((name) => [name, name])), choice.printer);
  fill(selects.process, sorted(shortNames(processes)), choice.process);
  fill(selects.filament, sorted(shortNames(filaments)), choice.filament);
}

type Labelled = [value: string, text: string];

function sorted(options: Labelled[]): Labelled[] {
  return options.sort(([, a], [, b]) => a.localeCompare(b, 'en', { numeric: true }));
}

function fill(select: HTMLSelectElement, options: Labelled[], chosen: string): void {
  select.replaceChildren(...options.map(([value, text]) => new Option(text, value)));
  select.value = chosen;
  select.disabled = false;
}

/** Without the printer they are for, unless that is what tells two of them apart. */
function shortNames(names: string[]): Labelled[] {
  const short = (name: string) => name.replace(/(.)@.*/, '$1').trim();
  const count = (text: string) => names.filter((name) => short(name) === text).length;

  return names.map((name) => [name, count(short(name)) > 1 ? name : short(name)]);
}

function remember(choice: Choice): void {
  try {
    localStorage.setItem(REMEMBERED, JSON.stringify(choice));
  } catch {
    // Some browsers keep nothing for this page. It then starts with what is usual.
  }
}

function recall(): Choice | undefined {
  try {
    const found = JSON.parse(localStorage.getItem(REMEMBERED) ?? 'null') as Partial<Choice> | null;
    const { brand, printer, process, filament } = found ?? {};
    const isWhole = [brand, printer, process, filament].every((name) => typeof name === 'string');

    return isWhole ? (found as Choice) : undefined;
  } catch {
    return undefined;
  }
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
  const { settings } = result;
  const facts: Record<string, string> = {
    '#name': result.name,
    '#size': `${result.size.map((length) => length.toFixed(1)).join(' × ')} mm`,
    '#triangles': number.format(result.triangles),
    '#layers': number.format(result.regions.layerEnds.length),
    '#layer-height': `${settings.layerHeight} mm, first ${settings.firstLayerHeight} mm`,
    '#temperatures': `${settings.nozzleTemperature} °C, bed ${settings.bedTemperature} °C`,
    '#firmware': FIRMWARES[settings.firmware] ?? settings.firmware,
  };

  for (const [selector, text] of Object.entries(facts)) {
    element(selector).textContent = text;
  }

  element<HTMLElement>('#changes').hidden = settings.changes.length === 0;
  element('#changes ul').replaceChildren(
    ...settings.changes.map((change) => {
      const item = document.createElement('li');
      item.textContent = change;

      return item;
    }),
  );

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
  const { layerHeight, firstLayerHeight } = result.settings;
  const height = (layer ? firstLayerHeight + (layer - 0.5) * layerHeight : firstLayerHeight / 2).toFixed(2);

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
