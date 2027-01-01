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
 * The water a waterway flows in, painted again over the waterways' lines, so that a river is a
 * line where it is narrower than its area and its area where it is not.
 *
 * OpenStreetMap maps a river twice where it is wide, as a line along its middle and as the area of
 * its water, and draws a line through a lake from the river's mouth to its outflow. `waterway_line`
 * draws every line, and over the water it is drawn on it was a stripe wherever a theme gives the
 * line a colour of its own: `night` gives it a lighter blue, so that a river reads on the dark
 * ground, and the Rhine through Basel came out as a pale line down a dark one. Painted over the
 * lines, the water areas hide them where they are, and leave them where the river is a line.
 *
 * Every water area, in the colour `natural_overlay` fills it with, which is where the same areas
 * are painted under the relief and the land's other covers. The lines of a waterway carry no
 * polygons, so this layer reads the areas from `natural`; and it is drawn before the sea, which
 * covers the lines of the rivers that reach it, and before the depth of the sea, which this would
 * otherwise cover where a lake is mapped as both, as the Caspian is.
 */
export default {
    id: 'waterway_area',
    sourceLayer: 'natural',
    type: 'fill',
    filter: [
        'all',
        ['==', ['geometry-type'], 'Polygon'],
        ['==', ['get', 'natural'], 'water'],
    ],
    paint: {
        'fill-antialias': false,
        'fill-color': theme.naturalWaterFillColor,
    },
}
