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
import {SETTLEMENT_INK} from "./place.js";

/** What a place is worth, as the recipe ranked it: its people, and more for a capital. */
const RANK = ['to-number', ['get', 'rank'], 0];

/** A country's capital: what `capital` says of the seat of the government of a country. */
const CAPITAL = ['match', ['get', 'capital'], ['yes', '2'], true, false];

/**
 * The settlements on a map of a country or larger: a dot, and the name beside it.
 *
 * Below zoom 8 a city is smaller than its name, and a name centred on it covers the city, the
 * country round it and the next city along. So the dot says where it is, and the name stands on
 * whichever side of it has room. A country's capital has a ring round its dot, which is how an
 * atlas tells a capital apart, and how this map tells one apart from a larger city near it. From
 * zoom 8, `point_place` names the settlements on the ground they cover.
 *
 * Plain type, a size larger for the cities ranked at a million and a half and another for those
 * at ten million, under the countries' bold, and in the grey `point_place` letters each class in
 * from zoom 8. Which settlements a tile carries is the recipe's: the best three of each quarter
 * of a tile's width, from a zoom before the ladder would name them, and the rank they are chosen
 * by orders them here: a country's capital counts four times its people, so the capitals are
 * placed first. The dot and the name are placed together or not at all, so no dot is left
 * without its name and no name without its place.
 */
export default {
    id: 'point_city',
    type: 'symbol',
    sourceLayer: 'point',
    attributes: TRANSLATIONS,
    minzoom: 2,
    maxzoom: 8,
    filter: ['in', ['get', 'place'], ['literal', ['city', 'town', 'village', 'municipality']]],
    layout: {
        'icon-image': ['case', CAPITAL, 'place-capital-8', 'place-6'],
        'text-font': ['Noto Sans Regular'],
        'text-field': ['get', 'name'],
        'text-size': ['step', RANK, 11, 1.5e6, 12, 10e6, 13],
        'text-variable-anchor': ['left', 'right', 'top', 'bottom'],
        'text-radial-offset': 0.6,
        'text-max-width': 8,
        'symbol-sort-key': ['-', RANK],
    },
    paint: {
        'icon-color': SETTLEMENT_INK,
        'icon-halo-color': theme.placeTextHaloColor,
        'icon-halo-width': 1,
        'text-color': SETTLEMENT_INK,
        'text-halo-color': theme.placeTextHaloColor,
        'text-halo-width': 1.5,
        'text-halo-blur': 0.5,
    },
};
