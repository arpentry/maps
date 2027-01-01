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
import {asLayerObject} from "../../utils/utils.js";
import {HANDOVER_DRAWN, HANDOVER_ZOOM} from "../landcover/style.js";
import theme from "../../theme.js";

/**
 * The trees, wherever they stand: the ground under a canopy of 3 m and more, traced from Meta and
 * WRI's canopy height map (`CANOPY_HEIGHT` in `src/lib.rs`). OpenStreetMap maps the woods and
 * some of the trees of a street; this is every crown a satellite saw, in a garden, a courtyard or
 * a hedgerow as in a forest.
 *
 * Drawn in the colour of a wood, so that a wood OpenStreetMap maps and the canopy over it are one
 * green, and after every other ground: a park keeps its own colour between its trees. The water,
 * the buildings and the roads come after it, so a crown that overhangs a street is covered by the
 * street, and so are the trees the map sees in the swell of a lake.
 *
 * It starts where OpenStreetMap's ground does: below, the land cover has the forests. The outlines
 * are traced at a metre, so up to zoom 15, where a metre is under a quarter of a pixel, the chain
 * merges and simplifies them into a level per zoom, and from 16 they are drawn as traced.
 */
export default asLayerObject({
    id: 'canopy_fill',
    type: 'fill',
    sourceLayer: 'canopy',
    // From half a zoom before its tiles begin: see `HANDOVER_DRAWN`.
    minzoom: HANDOVER_DRAWN,
    sourceQueries: [
        {"minzoom": HANDOVER_ZOOM, "maxzoom": 20, "from": "canopy"},
    ],
    generalize: {
        by: 'canopy',
        top: 15,
        bottom: HANDOVER_ZOOM,
        merge_down_to: HANDOVER_ZOOM,
    },
    paint: {
        'fill-antialias': false,
    },
    filter: ['==', ['geometry-type'], 'Polygon'],
    directives: [
        {
            filter: ['==', ['get', 'canopy'], 'tree'],
            'fill-color': theme.naturalWoodBackgroundFillColor,
        },
    ],
});
