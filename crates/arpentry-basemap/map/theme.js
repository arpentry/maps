/**
 Licensed under the Apache License, Version 2.0
 (the "License"); you may not use this file except in compliance with
 the License.  You may obtain a copy of the License at

 http://www.apache.org/licenses/LICENSE-2.0

 Unless required by applicable law or agreed to in writing, software
 distributed under the License is distributed on an "AS IS" BASIS,
 WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 See the License for the specific language governing permissions and
 limitations under the License.
 **/

/**
 * Selects the theme the style is built against.
 *
 * Set `ARPENTRY_THEME` to the name of a file in `themes/` to build with a
 * different palette, for example:
 *
 *     ARPENTRY_THEME=night arpentry-basemap serve map/map.js data
 *
 * The Java project, which these modules come from, reads `BAREMAPS_THEME`.
 *
 * The themes are imported statically rather than resolved on demand: the map is
 * evaluated as ES modules by an embedded engine (`arpentry-script`), and a static
 * graph keeps that working without relying on dynamic import or top-level await. Every theme
 * is therefore built, whichever one is asked for, so each has to be cheap. The
 * ones that are not are the eight drawn for a reader with a colour vision
 * deficiency, each of which measures the whole palette against a model of that
 * reader's eye; those are written out, as `palettes.js` makes them, and are read
 * here rather than worked out. The rest are a transform of a colour at a time, which is a
 * few thousand conversions and not measurable against the rest of the build.
 */
import achromatomaly from './themes/achromatomaly.js';
import achromatopsia from './themes/achromatopsia.js';
import contrast from './themes/contrast.js';
import dark from './themes/dark.js';
import day from './themes/day.js';
import deuteranomaly from './themes/deuteranomaly.js';
import deuteranopia from './themes/deuteranopia.js';
import grayscale from './themes/grayscale.js';
import light from './themes/light.js';
import night from './themes/night.js';
import openstreetmap from './themes/openstreetmap.js';
import protanomaly from './themes/protanomaly.js';
import protanopia from './themes/protanopia.js';
import transportation from './themes/transportation.js';
import tritanomaly from './themes/tritanomaly.js';
import tritanopia from './themes/tritanopia.js';

/**
 * The palettes, drawn a colour at a time. Each states every colour it draws, the light falling on
 * the relief included, because how much light a slope takes depends on the ground it falls on.
 *
 * - `openstreetmap`, the colours OpenStreetMap is read in, which every derived theme is made from.
 *   The Java project calls it `default`.
 * - `day` and `night`, the map for reading: hue kept for what a reader looks for, and the rest
 *   flattened towards the ground, by daylight and after dark.
 * - `light` and `dark`, the backdrops for a thematic map (`utils/backdrop.js`), which leave colour
 *   to the data drawn over them.
 */
const palettes = {
    dark,
    day,
    light,
    night,
    openstreetmap,
};

/**
 * The themes made by putting a palette through a transform of each colour, which is what a colour
 * ought to get: grey for a reader who sees no hue, a shift for one who confuses two. The hillshade
 * colours are the exception. They are not the colour of anything, they are the light falling on
 * it, and a transform does not move the sun: inverting them turns the lit slopes dark and the
 * shaded ones light, which reads as terrain pressed into the ground rather than standing out of it.
 * So a derived theme takes them from `openstreetmap` unchanged. White adds light and a neutral
 * dark adds shadow whatever they are drawn over, so they hold across every derived theme.
 *
 * A key a derived theme does not state arrives in it in `openstreetmap`'s colour, as it does in
 * `day` and `night`. The eight palettes drawn for a reader with a colour vision deficiency are
 * written out from what `palettes.js` makes of `openstreetmap`, and state every key but the colour
 * of what the reader has chosen, which is the same for every reader: a key added to
 * `openstreetmap` is added to each of them with the colour `palettes.js` gives it, which
 * `tests/themes.rs` checks. Left out, it was drawn in `openstreetmap`'s hue on a palette that has
 * none.
 */
const derived = {
    achromatomaly,
    achromatopsia,
    contrast,
    deuteranomaly,
    deuteranopia,
    grayscale,
    protanomaly,
    protanopia,
    transportation,
    tritanomaly,
    tritanopia,
};

const relief = Object.fromEntries(Object.entries(openstreetmap)
    .filter(([key]) => key.startsWith('terrainHillshade')));

const themes = {
    ...palettes,
    ...Object.fromEntries(Object.entries(derived).map(([key, theme]) => [key, {...openstreetmap, ...theme, ...relief}])),
};

/**
 * The program exposes the process environment to the modules as a global `env`
 * object, as the Java project does. It is absent where nothing provides it, and the map is then
 * drawn by `day`, the theme the site opens in, so that a map served locally is the one published.
 */
function selected() {
    if (typeof env !== 'undefined' && env && env.ARPENTRY_THEME) {
        return env.ARPENTRY_THEME;
    }
    return 'day';
}

const name = selected();

if (!Object.prototype.hasOwnProperty.call(themes, name)) {
    throw new Error(
        `Unknown theme '${name}'. Set ARPENTRY_THEME to one of: ${Object.keys(themes).sort().join(', ')}.`,
    );
}

export default themes[name];
