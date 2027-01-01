// SPDX-License-Identifier: AGPL-3.0-only

/** Puts all the files of each brand's profiles into one, in web/public/profiles, so that the page can load a brand. */

import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';

const source = new URL('../reference/src/resources/profiles/', import.meta.url);
const target = new URL('public/profiles/', import.meta.url);

/** Bambu Lab's printers take a kind of file that is not made here. The other is no brand. */
const LEFT_OUT = ['BBL', 'blacklist'];
const LISTS = ['machine_model_list', 'process_list', 'filament_list', 'machine_list'];

const read = (path) => JSON.parse(readFileSync(new URL(encodeURI(path), source), 'utf8'));

rmSync(target, { recursive: true, force: true });
mkdirSync(target, { recursive: true });

const brands = [];

for (const file of readdirSync(source).sort()) {
  const id = file.replace(/\.json$/, '');
  if (id === file || LEFT_OUT.includes(id)) continue;

  const index = read(file);
  const pack = { [file]: index };

  for (const { sub_path: path } of LISTS.flatMap((list) => index[list] ?? [])) {
    const whole = `${id}/${path}`;
    if (existsSync(new URL(encodeURI(whole), source))) pack[whole] = read(whole);
  }

  writeFileSync(new URL(encodeURI(file), target), JSON.stringify(pack));
  if (index.machine_list?.length) brands.push({ id, name: index.name ?? id });
}

brands.sort((a, b) => a.name.localeCompare(b.name, 'en'));
writeFileSync(new URL('index.json', target), JSON.stringify(brands));
console.log(`Packed the profiles of ${brands.length} brands.`);
