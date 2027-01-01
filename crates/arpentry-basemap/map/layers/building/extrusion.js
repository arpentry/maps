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
import {BY_ZONING} from './fill.js';

/**
 * The buildings stood up, to the heights the recipe of `building` measures them at, for a reader
 * looking at the map at an angle.
 *
 * Hidden: the map is read from above, where a building stood up shows only its roof and loses the
 * outline that tells it from its neighbour. A page shows the layer when the reader asks for it,
 * and the tiles carry the heights whether it is shown or not.
 *
 * An outline its parts cover carries no height, and only the parts stand, each to its own: it is
 * tagged with the height of the tallest, and stood up to that it would bury the others. One with a
 * part or two, a church with its tower, stands to its own height, and the tower rises out of it.
 * The buildings rise from flat at 15 to their full height at 16, growing as the reader comes
 * down to them rather than appearing at once.
 *
 * In the colour a building has flat, the land's. A colour per part, from `building:colour`,
 * would flicker where two parts overlap at the same height, which MapLibre cannot order
 * (maplibre/maplibre-gl-js#3157 and #3187).
 *
 * And slightly transparent, so that the streets and the ground behind a building still read
 * through it: this is a map read for its streets and places, not a model of the city. MapLibre
 * draws the buildings together and lays them over the map at this opacity, so a building never
 * shows through another, only the map under them.
 */
export default {
    id: 'building_extrusion',
    type: 'fill-extrusion',
    sourceLayer: 'building',
    minzoom: 15,
    layout: {
        visibility: 'none',
    },
    paint: {
        'fill-extrusion-base': [
            'interpolate',
            ['linear'],
            ['zoom'],
            15, 0,
            16, ['coalesce', ['get', 'extrusion:base'], 0],
        ],
        'fill-extrusion-height': [
            'interpolate',
            ['linear'],
            ['zoom'],
            15, 0,
            16, ['get', 'extrusion:height'],
        ],
        'fill-extrusion-color': BY_ZONING,
        'fill-extrusion-opacity': 0.8,
    },
    filter: ['all',
        ['==', ['geometry-type'], 'Polygon'],
        ['has', 'extrusion:height'],
        ['!=', ['get', 'building'], 'no'],
        ['!=', ['get', 'building:part'], 'no'],
    ],
}
