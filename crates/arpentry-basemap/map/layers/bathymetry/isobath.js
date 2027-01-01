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
import {withSortKeys, asLayerObject} from "../../utils/utils.js";
import theme from "../../theme.js";

/**
 * The depth contours.
 *
 * Every fifth one is drawn more heavily, so that the depth can be read without counting lines.
 * Which one that is comes from the tile, as it does for the land's contours, because the interval
 * changes with the zoom level and a filter on the depth would have to change with it.
 *
 * Unlike the land's contours the heavier ones are drawn from the start. Elevation contours below
 * zoom 12 are a line across every hillside saying what the shading has already said, but the sea
 * floor is flat enough that the five-thousand-metre isobath draws a handful of lines across an
 * ocean, and those lines are the edge of the abyssal plains, which is the shape of the basin.
 *
 * The others wait for zoom 5, where the labels start and the map shows a sea rather than an
 * ocean. Below it every thousand metres is a line, and the ridges, the seamounts and the margins
 * of every ocean come out as a tangle of rings a pixel or two apart that is the strongest thing
 * on the water and says less than the bands it outlines: the bands step at the same depths, so
 * the shape is still there without the lines.
 */
export default asLayerObject({
    id: 'bathymetry_isobath',
    type: 'line',
    sourceLayer: 'isobath',
    directives: withSortKeys([
        {
            filter: ['==', ['get', 'index'], 'yes'],
            // Stated, so that the zoom the others start at is read as a step and not as where
            // the whole layer starts: see `claimed` in `utils.js`.
            minzoom: 0,
            'line-color': theme.bathymetryIsobathIndexLineColor,
            'line-width-stops': [2, 0.5, 16, 1.8],
        },
        {
            filter: ['!', ['has', 'index']],
            minzoom: 5,
            'line-color': theme.bathymetryIsobathLineColor,
            'line-width-stops': [5, 0.4, 16, 1.1],
        },
    ]),
});
