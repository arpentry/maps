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
 * The names of the seas: the parts of an ocean, from the Mediterranean to the Gulf of Mexico
 * and the Sulu Sea.
 *
 * In italic and the water's ink, as the oceans and the lakes are, smaller than an ocean's and
 * less spaced. A sea is a point in OpenStreetMap, with nothing to say how large it is, so the
 * recipe names them all from zoom 3, and they give way to every name on land, being listed
 * before them in `map.js`: a sea's name is placed where the coast leaves it room.
 */
export default {
    id: 'point_sea',
    type: 'symbol',
    sourceLayer: 'point',
    attributes: TRANSLATIONS,
    minzoom: 3,
    filter: ['==', ['get', 'place'], 'sea'],
    layout: {
        'text-font': ['Noto Sans Italic'],
        'text-field': ['get', 'name'],
        'text-size': ['interpolate', ['linear'], ['zoom'], 3, 11, 8, 14],
        'text-letter-spacing': 0.1,
        'text-max-width': 6,
    },
    paint: {
        'text-color': theme.waterwayTextColor,
        'text-halo-color': theme.waterwayTextHaloColor,
        'text-halo-width': 1,
        'text-halo-blur': 0.5,
    },
};
