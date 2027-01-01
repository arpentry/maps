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
 * The names of the divisions of a country: states, provinces, regions, counties, districts.
 *
 * Which of them a tile carries is the recipe's decision, made from the boundary each is the
 * label of. A first-level division, a state or a province or whatever its country calls it, is
 * named from zoom 3 once its outline holds its name, so the states of the largest countries come
 * first and a canton waits for a map of its country; any other division from 6; and a region
 * that is a name for a stretch of country rather than a division of one, the Costa Brava or the
 * Oklahoma panhandle, is ranked like a town and left to the larger zooms.
 *
 * They are lettered in the purple of the boundaries, because a border and the name of what it
 * encloses are one thing said twice, and in spaced capitals, which is how a map has always said
 * area: a city is a dot and a name beside it, and a division is a name spread over the ground.
 * They give way to the settlements, being listed before them in `map.js`: Île-de-France was
 * placed before Paris and hid it.
 *
 * They stop at zoom 11 rather than reappear on a map of a city: the name of a canton over a
 * street corner locates nothing.
 */
export default {
    id: 'point_region',
    type: 'symbol',
    sourceLayer: 'point',
    attributes: TRANSLATIONS,
    minzoom: 3,
    maxzoom: 11,
    filter: [
        'in', ['get', 'place'],
        ['literal', ['state', 'province', 'region', 'county', 'district']],
    ],
    layout: {
        'text-font': ['Noto Sans Regular'],
        'text-field': ['get', 'name'],
        'text-transform': 'uppercase',
        'text-size': ['interpolate', ['linear'], ['zoom'], 3, 10, 8, 12],
        'text-letter-spacing': 0.12,
        'text-max-width': 8,
        'symbol-sort-key': ['-', ['to-number', ['get', 'rank'], 0]],
    },
    paint: {
        'text-color': theme.placeRegionTextColor,
        'text-halo-color': theme.placeCountryTextHaloColor,
        'text-halo-width': 1.5,
        'text-halo-blur': 0.5,
    },
};
