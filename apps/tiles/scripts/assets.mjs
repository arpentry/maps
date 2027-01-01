// Copies the sprites and the glyphs beside the map document into `dist/assets`, where the
// style asks for them; `arpentry-basemap serve` answers the same files in development. What
// they hold, and what to add when labels go blank, is in the map's README.

import {cp, rm} from 'node:fs/promises';
import {dirname, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const from = resolve(here, '../../../crates/arpentry-basemap/map/assets');
const into = resolve(here, '../dist/assets');

// Replaced whole, so a file removed beside the document does not linger in the build.
await rm(into, {recursive: true, force: true});
await cp(from, into, {recursive: true});

process.stderr.write(`assets: ${from} -> dist/assets\n`);
