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
 * The main roads below zoom 6, where a country fits on the screen: one line each, without a
 * casing, in colours of their own. `highway_outline` and `highway_line` take over from 6.
 *
 * At these scales a road is a hair across a country, and a border is another. Drawn as they are
 * from 6 on, a grey line in a darker grey casing, the motorways and the borders were two webs of
 * thin grey lines that a reader could not tell apart; and the casing, half a pixel either side of
 * a gap half a pixel wide, was most of what was drawn. So a road here is a single line, in a
 * colour no border is drawn in. The two classes are drawn alike but for their colour, because one
 * route is often both, a motorway round each town and a trunk road between them, and a route
 * that changed weight with its class would read as several.
 *
 * It stops at the hand-over by its opacity rather than by its `maxzoom`, which is a zoom later.
 * MapLibre builds a tile with the layers drawn at the tile's zoom, and in the last tenth of a zoom
 * before the hand-over it already draws the middle of the screen from the tiles of the hand-over's
 * zoom (`HANDOVER_DRAWN` says why): stopped by its `maxzoom` there, this layer was not built into
 * those tiles, and the cased roads, which are, are not drawn yet, so the middle of the screen had
 * no roads at all. Built into them, it draws them until the cased roads do.
 */
export default asLayerObject({
    id: 'highway_overview',
    sourceLayer: 'highway',
    type: 'line',
    maxzoom: HANDOVER_ZOOM + 1,
    layout: {
        'line-cap': 'round',
        'line-join': 'round',
    },
    paint: {
        'line-opacity': ['step', ['zoom'], 1, HANDOVER_ZOOM, 0],
    },
    filter: ['==', ['geometry-type'], 'LineString'],
    directives: withSortKeys([
        {
            filter: ['==', ['get', 'highway'], 'motorway'],
            'line-color': theme.highwayMotorwayOverviewLineColor,
            'line-width-stops': theme.highwayOverviewLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'trunk'],
            'line-color': theme.highwayTrunkOverviewLineColor,
            'line-width-stops': theme.highwayOverviewLineWidth,
        },
    ]),
});
