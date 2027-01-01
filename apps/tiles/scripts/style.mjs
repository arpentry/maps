// Writes a MapLibre style per theme into `dist`, and `themes.json`, which names them.
//
// The map is one source of truth for what the map looks like -- the JavaScript modules under
// `crates/arpentry-basemap/map/` -- so the style is derived from it at build time rather than
// kept beside it and edited twice. The compiler is `arpentry-basemap compile`, so the style
// the site ships and the style `arpentry-basemap serve` hands a local viewer come out of the
// same code.
//
// A theme is chosen when the modules are evaluated, through `ARPENTRY_THEME`, so a themed
// style is the map evaluated in that palette and compiled by that same compiler -- never a
// style edited afterwards, which would be a second place that decides what the map looks like.
//
// The map is drawn from what Overture Maps publishes: the document's Overture flavor, chosen
// as a theme is, through `ARPENTRY_FLAVOR` (`map/flavor.js`). The styles have to be of the
// flavor the archive was exported in, which `ARCHIVE_KEY` in `wrangler.toml` names: a style
// asks for layers only its own flavor's tiles carry.
//
// The one thing that differs from the document is where the tiles come from: the document
// names a local pipeline (`localhost:9000`), and the styles are served by the Worker that
// answers the tiles, so the compiler is asked to relocate the style to paths on that
// Worker's origin -- the tiles, and the sprites and glyphs beside them, so the same build
// draws from `wrangler dev`, from `*.workers.dev` and from `tiles.arpentry.com`. A reader
// resolves the paths against the origin it fetched the style from.

import {execFileSync} from 'node:child_process';
import {mkdirSync, writeFileSync} from 'node:fs';
import {dirname, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '../../..');
const map = 'crates/arpentry-basemap/map/map.js';
const out = resolve(here, '../dist');

// The Worker answers `/tiles.json` with a redirect to the archive's current generation, so
// the style names no generation and never goes stale when the archive is replaced.
const TILES = '/tiles.json';

// What the map is drawn from, as `map/flavor.js` names it.
const FLAVOR = 'overture';

// The themes the page offers, each named as the module in the map's `themes/` that draws it.
// The map has more themes than the page offers, and adding one here is all it takes to offer
// it: `day` and `night` are the map for reading, `light` and `dark` the backdrops for a
// thematic map, and `openstreetmap` the colours OpenStreetMap itself is read in.
//
// The first is the theme the map opens in, served as `style.json`, so that a reader who asks
// for the style without naming a theme gets the map the project draws; the page offers the
// rest in this order.
const THEMES = ['day', 'night', 'light', 'dark', 'openstreetmap'];
const [DEFAULT] = THEMES;

mkdirSync(out, {recursive: true});
const styles = {};
for (const theme of THEMES) {
    styles[theme] = write(theme === DEFAULT ? 'style.json' : `style.${theme}.json`, compile(theme));
}

writeFileSync(resolve(out, 'themes.json'), JSON.stringify(styles));
process.stderr.write(`themes.json: ${Object.keys(styles).join(', ')}\n`);

// The style of the map evaluated in one theme.
function compile(theme) {
    const compiled = execFileSync(
        'cargo',
        [
            ...['run', '-q', '-p', 'arpentry-basemap', '--'],
            ...['compile', map, 'style', '--tilejson', TILES],
        ],
        {
            cwd: root,
            encoding: 'utf8',
            maxBuffer: 64 * 1024 * 1024,
            env: {...process.env, ARPENTRY_THEME: theme, ARPENTRY_FLAVOR: FLAVOR},
        },
    );
    return JSON.parse(compiled);
}

// Writes one style, and answers the path the page asks for it by.
function write(name, style) {
    const json = JSON.stringify(style);
    writeFileSync(resolve(out, name), json);
    process.stderr.write(`${name}: ${style.layers.length} layers, ${json.length} bytes\n`);
    return `/${name}`;
}
