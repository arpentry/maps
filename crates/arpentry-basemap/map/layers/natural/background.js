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

import {asLayerObject, withSortKeys} from "../../utils/utils.js";
import {HANDOVER_ZOOM} from "../landcover/style.js";
import theme from "../../theme.js";

/**
 * Every value a directive here or in `natural_overlay` draws, but `water`. These are the ground,
 * which below the zoom the land cover hands over at is drawn from the survey of the world rather
 * than from what mappers have mapped.
 */
const COVER = [
    'grassland',
    'heath',
    'scrub',
    'wood',
    'beach',
    'glacier',
    'mud',
    'shingle',
    'wetland',
    'bare_rock',
    'sand',
    'scree',
];

export default asLayerObject({
    id: 'natural_background',
    type: 'fill',
    sourceLayer: 'natural',
    sourceQueries: [
        {"minzoom": 1, "maxzoom": 20, "from": "natural"},
    ],
    generalize: {
        // The lakes are drawn at every level: the land cover has no water, and a lake is
        // mapped the world over. Superior, Victoria, Baikal and Ladoga reach the small
        // scales this way alone, and the Caspian this way and as the sea.
        by: 'natural',
        values: ['water', ...COVER],
        minzoom: Object.fromEntries(COVER.map((value) => [value, HANDOVER_ZOOM])),
    },
    paint: {
        'fill-antialias': false,
    },
    filter: ['==', ['geometry-type'], 'Polygon'],
    directives: withSortKeys([
        {
            filter: ['==', ['get', 'natural'], 'glacier'],
            'fill-color': theme.naturalGlacierBackgroundFillColor,
        },
        {
            filter: ['==', ['get', 'natural'], 'wood'],
            'fill-color': theme.naturalWoodBackgroundFillColor
        },
        {
            filter: ['==', ['get', 'natural'], 'scrub'],
            'fill-color': theme.naturalScrubOverlayFillColor
        },
        {
            filter: ['==', ['get', 'natural'], 'heath'],
            'fill-color': theme.naturalHeathBackgroundFillColor
        },
        {
            filter: ['==', ['get', 'natural'], 'grassland'],
            'fill-color': theme.naturalGrasslandBackgroundFillColor
        },
        {
            filter: ['==', ['get', 'natural'], 'scree'],
            'fill-color': theme.naturalScreeBackgroundFillColor
        },
        {
            filter: ['==', ['get', 'natural'], 'bare_rock'],
            'fill-color': theme.naturalBareRockBackgroundFillColor
        },
        {
            filter: ['==', ['get', 'natural'], 'shingle'],
            'fill-color': theme.naturalShingleBackgroundFillColor
        },
    ]),
});
