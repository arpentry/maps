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

/**
 * The depth of the index isobaths.
 *
 * The tile carries the elevation it measured, which below the sea is negative, and a chart writes a
 * depth as how far down it is rather than as how high. The sign is dropped here rather than in the
 * tile, so that what the tile says stays what was measured and this stays a decision about how it
 * is written.
 *
 * From zoom 5, below which the map shows whole oceans and the same few depths would be written
 * across them over and over.
 */
export default {
    id: 'bathymetry_isobath_label',
    type: 'symbol',
    sourceLayer: 'isobath',
    minzoom: 5,
    filter: ['==', ['get', 'index'], 'yes'],
    layout: {
        // One label at the middle of each isobath rather than one every so many pixels along it.
        // An isobath is cut at the edge of the tile that carries it, so the pieces are short and
        // uneven, and spacing labels along them leaves the short pieces unlabelled.
        'symbol-placement': 'line-center',
        'text-field': ['to-string', ['abs', ['to-number', ['get', 'level']]]],
        'text-font': ['Noto Sans Regular'],
        'text-size': ['interpolate', ['linear'], ['zoom'], 5, 9, 16, 11],
        'text-max-angle': 25,
        'text-padding': 8,
        'text-rotation-alignment': 'map',
    },
    paint: {
        'text-color': theme.bathymetryIsobathTextColor,
        'text-halo-color': theme.bathymetryIsobathTextHaloColor,
        'text-halo-width': 1.2,
        'text-halo-blur': 0.5,
    },
};
