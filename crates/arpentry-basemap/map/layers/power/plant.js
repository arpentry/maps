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
import flavor from "../../flavor.js";

export default {
    id: 'power_plant',
    type: 'fill',
    sourceLayer: 'power',
    sourceQueries: [
        {"minzoom": 13, "maxzoom": 20, "from": flavor.lines, "filter": ["in", ["get", "power"], ["literal", ["cable", "line", "minor_line", "plant", "substation"]]]},
        {"minzoom": 13, "maxzoom": 20, "from": flavor.areas, "filter": ["in", ["get", "power"], ["literal", ["cable", "line", "minor_line", "plant", "substation"]]]},
    ],
    paint: {
        'fill-antialias': false,
        'fill-color': theme.powerPlantBackgroundFillColor,
        'fill-outline-color': theme.powerPlantBackgroundOutlineColor,
    },
    // Polygons only: the source layer carries the power lines too, and a fill triangulates
    // whatever it is given (see `highway_pedestrian_area`).
    filter: ['all',
        ['==', ['geometry-type'], 'Polygon'],
        ['any', ['==', ['get', 'power'], 'plant'], ['==', ['get', 'power'], 'substation']],
    ],
}
