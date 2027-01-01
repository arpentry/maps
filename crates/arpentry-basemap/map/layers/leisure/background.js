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
import {HANDOVER_DRAWN, HANDOVER_ZOOM} from "../landcover/style.js";
import theme from "../../theme.js";

/**
 * Every value of `leisure` is a use of the land, so the layer starts with the other uses. Below
 * that zoom the nature reserves it outlines covered more of the world than every wood in the
 * tiles, the largest of them Greenland's national park and reserves drawn over the open ocean.
 */
export default asLayerObject({
    id: 'leisure_background',
    type: 'fill',
    sourceLayer: 'leisure',
    // From half a zoom before its tiles begin: see `HANDOVER_DRAWN`.
    minzoom: HANDOVER_DRAWN,
    sourceQueries: [
        {"minzoom": HANDOVER_ZOOM, "maxzoom": 20, "from": "leisure", "filter": ["has", "leisure"]},
    ],
    generalize: {
        by: 'leisure',
        bottom: HANDOVER_ZOOM,
        values: [
            'garden',
            'golf_course',
            'marina',
            'nature_reserve',
            'park',
            'pitch',
            'sports_centre',
            'stadium',
            'swimming_pool',
            'track'
        ],
    },
    paint: {
        'fill-antialias': false,
    },
    filter: ['==', ["geometry-type"], 'Polygon'],
    directives: withSortKeys([
        {
            filter: ['==', ['get', 'leisure'], 'golf_course'],
            'fill-color': theme.leisureGolfCourseBackgroundFillColor,
        },
        {
            filter: ['==', ['get', 'leisure'], 'sports_centre'],
            'fill-color': theme.leisureSportsCentreBackgroundFillColor,
        },
        {
            filter: ['==', ['get', 'leisure'], 'garden'],
            'fill-color': theme.leisureGardenBackgroundFillColor,
        },
        {
            filter: ['==', ['get', 'leisure'], 'park'],
            'fill-color': theme.leisureParkBackgroundFillColor,
        },
    ]),
});
