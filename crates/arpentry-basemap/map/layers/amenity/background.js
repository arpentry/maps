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
 * The grounds of a school, a hospital, a cemetery: uses of the land, so the layer starts with the
 * other uses.
 */
export default asLayerObject({
    id: 'amenity_background',
    type: 'fill',
    sourceLayer: 'amenity',
    // From half a zoom before its tiles begin: see `HANDOVER_DRAWN`.
    minzoom: HANDOVER_DRAWN,
    sourceQueries: [
        {"minzoom": HANDOVER_ZOOM, "maxzoom": 20, "from": "amenity"},
    ],
    generalize: {
        // Every value a directive here, in `amenity_overlay` or in `amenity_fountain` draws, and
        // no other: the tiles carried prisons, clinics and refugee sites, which nothing draws.
        by: 'amenity',
        bottom: HANDOVER_ZOOM,
        values: [
            'kindergarten',
            'school',
            'college',
            'university',
            'hospital',
            'grave_yard',
            'place_of_worship',
            'bicycle_parking',
            'motorcycle_parking',
            'parking',
            'parking_space',
            'fountain',
        ],
    },
    paint: {
        'fill-antialias': false,
    },
    filter: ['==', ["geometry-type"], 'Polygon'],
    directives: withSortKeys([
        {
            filter: ['==', ['get', 'amenity'], 'kindergarten'],
            'fill-color': theme.amenityKinderGartenFillColor,
        },
        {
            filter: ['==', ['get', 'amenity'], 'school'],
            'fill-color': theme.amenitySchoolFillColor,
        },
        {
            filter: ['==', ['get', 'amenity'], 'college'],
            'fill-color': theme.amenityCollegeBackgroundFillColor,
        },
        {
            filter: ['==', ['get', 'amenity'], 'university'],
            'fill-color': theme.amenityUniversityBackgroundFillColor,
        },
        {
            filter: ['==', ['get', 'amenity'], 'hospital'],
            'fill-color': theme.amenityHospitalBackgroundFillColor,
        },
        {
            filter: ['==', ['get', 'amenity'], 'grave_yard'],
            'fill-color': theme.amenityGraveYardBackgroundFillColor,
        },
        {
            // The same grey as `landuse=religious`, which is the other way the same ground is
            // tagged.
            filter: ['==', ['get', 'amenity'], 'place_of_worship'],
            'fill-color': theme.landuseReligiousBackgroundFillColor,
        },
    ]),
});
