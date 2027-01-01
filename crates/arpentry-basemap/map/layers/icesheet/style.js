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
import flavor from "../../flavor.js";
import theme from "../../theme.js";

/**
 * The zoom the ice sheet is read from: the handover in the flavor whose land cover draws
 * Antarctica's ice below it, and the first in the flavor that has no land cover, where nothing
 * else would and the continent would be bare ground.
 */
const FIRST = flavor.landcover ? HANDOVER_ZOOM : 0;

/** The zooms read from a level of the ice sheet: from the first up to 10. */
const LEVELS = Array.from({length: 10 - FIRST}, (_, index) => FIRST + index);

/**
 * The ice of Antarctica, which OpenStreetMap does not map: south of 60°S the land is taken to be
 * ice unless it is mapped as something else, so the ice sheet is the land less what is mapped, as
 * <https://osmdata.openstreetmap.de/> computes it (`src/lib.rs`). It is cut from the coastline
 * the ocean is drawn from, ice shelves included, so it meets the water exactly.
 *
 * From the zoom OpenStreetMap takes over at, as the rest of what it maps, where the land cover
 * draws Antarctica's ice below it with the rest of the world's; from zoom 0 where there is no
 * land cover (`FIRST`). Below zoom 10 each zoom reads a level of
 * its own, the site's pieces united and simplified to a pixel (`src/icesheet.rs`); from 10 the
 * pieces as the site cuts them, as the ocean is drawn from the water polygons.
 */
export default asLayerObject({
    id: 'icesheet',
    type: 'fill',
    sourceLayer: 'icesheet',
    // From half a zoom before its tiles begin, where they begin at the handover: see
    // `HANDOVER_DRAWN`.
    minzoom: flavor.landcover ? HANDOVER_DRAWN : 0,
    sourceQueries: [
        ...LEVELS.map((zoom) => ({"minzoom": zoom, "maxzoom": zoom + 1, "from": `icesheet.z${zoom}`})),
        {"minzoom": 10, "maxzoom": 20, "from": "icesheet"},
    ],
    paint: {
        'fill-antialias': false,
        'fill-color': theme.naturalGlacierBackgroundFillColor,
    },
});
