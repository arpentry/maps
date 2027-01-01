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
 * The names of the continents, which with the oceans' are what a map of the whole world is
 * lettered with.
 *
 * In spaced capitals, which say a name is spread over a great stretch of ground, and in the
 * countries' colour without their weight: from zoom 1 the largest countries are named inside them
 * in bold. Above the countries in `map.js`, so a continent keeps its room where the two meet.
 *
 * They stop after zoom 1. At 2 the world is 2,048 pixels across and its countries say more than
 * the continents' names, which stand where the continents' nodes are: Europe's on Germany,
 * Africa's on Chad. Placed first there, they hid three countries' names, Germany's among them,
 * and lettered after the countries they lost most of their own.
 *
 * Which continents is the recipe's decision: the seven, which say how many live on them, and not
 * the supercontinents mapped beside them, which do not.
 */
export default {
    id: 'point_continent',
    type: 'symbol',
    sourceLayer: 'point',
    attributes: TRANSLATIONS,
    maxzoom: 2,
    filter: ['==', ['get', 'place'], 'continent'],
    layout: {
        'text-font': ['Noto Sans Regular'],
        'text-field': ['get', 'name'],
        'text-transform': 'uppercase',
        'text-size': ['interpolate', ['linear'], ['zoom'], 0, 11, 1, 13],
        'text-letter-spacing': 0.3,
        'text-max-width': 8,
        'symbol-sort-key': ['-', ['to-number', ['get', 'rank'], 0]],
    },
    paint: {
        'text-color': theme.placeCountryTextColor,
        'text-halo-color': theme.placeCountryTextHaloColor,
        'text-halo-width': 1.5,
        'text-halo-blur': 0.5,
    },
};
