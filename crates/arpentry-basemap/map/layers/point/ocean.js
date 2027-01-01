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
import theme from "../../theme.js";
import {TRANSLATIONS} from "../../languages.js";

/**
 * The names of the oceans.
 *
 * Set as the names of water are, in italic and in the water's ink, as `natural_label` sets a
 * lake's, and spaced wide, since an ocean's name is spread over more of the world than any
 * other. Drawn from zoom 0 to 5: further in, the name stands at one point of a body of water
 * thousands of pixels across, and the seas name the parts of it the screen shows.
 *
 * An ocean belongs to no one language, and OpenStreetMap leaves its node without a `name` and
 * names it in each language apart, so the English name stands in where the reader's own is not
 * drawn: in the style as it is served, and on the page for a reader whose languages the tiles
 * do not carry (`languages.js`).
 */
export default {
    id: 'point_ocean',
    type: 'symbol',
    sourceLayer: 'point',
    attributes: TRANSLATIONS,
    maxzoom: 6,
    filter: ['==', ['get', 'place'], 'ocean'],
    layout: {
        'text-font': ['Noto Sans Italic'],
        'text-field': ['coalesce', ['get', 'name'], ['get', 'name:en']],
        'text-size': ['interpolate', ['linear'], ['zoom'], 0, 12, 5, 18],
        'text-letter-spacing': 0.25,
        'text-max-width': 6,
    },
    paint: {
        'text-color': theme.waterwayTextColor,
        'text-halo-color': theme.waterwayTextHaloColor,
        'text-halo-width': 1,
        'text-halo-blur': 0.5,
    },
};
