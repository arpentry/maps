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

/** What a place is worth, as the recipe ranked it: for a country, its people and a half again. */
const RANK = ['to-number', ['get', 'rank'], 0];

/**
 * The names of the countries.
 *
 * Which countries a tile carries is the recipe's decision: a country is named from the zoom at
 * which its outline holds its name, so Greenland is named at zoom 1 and Monaco once it has room.
 * What is left here is how each is set, and the type is sized by what the country is worth, in
 * three steps: the countries of a hundred million people and more, those of ten million, and the
 * rest. All of them bold, and in the boundaries' colour, which no other name on a map of a
 * continent is: the continents are spaced capitals, the divisions spaced capitals in a lighter
 * tone, and the cities plain names beside a dot.
 *
 * The countries win where their names and a city's want the same room, being listed after the
 * cities in `map.js`, and the most populous wins among them.
 */
export default {
    id: 'point_country_label',
    type: 'symbol',
    sourceLayer: 'point',
    attributes: TRANSLATIONS,
    minzoom: 1,
    maxzoom: 9,
    filter: ['==', ['get', 'place'], 'country'],
    layout: {
        'text-font': ['Noto Sans Bold'],
        'text-field': ['get', 'name'],
        'text-size': [
            'interpolate', ['linear'], ['zoom'],
            1, ['step', RANK, 10, 15e6, 11.5, 150e6, 13],
            5, ['step', RANK, 12, 15e6, 14, 150e6, 16],
        ],
        // Over two lines rather than across three countries: a name of several words is set
        // as a block, as an atlas sets it.
        'text-max-width': 7,
        'symbol-sort-key': ['-', RANK],
    },
    paint: {
        'text-color': theme.placeCountryTextColor,
        'text-halo-color': theme.placeCountryTextHaloColor,
        'text-halo-width': 1.5,
        'text-halo-blur': 0.5,
    },
};
