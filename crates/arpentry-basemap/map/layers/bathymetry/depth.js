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
 * The sea, coloured by how deep it is.
 *
 * The land is given its shape by shading and the sea cannot be: a hillshade needs a slope to catch
 * the light, and at the scales a map of the sea is read at there is none. A continental slope falls
 * four kilometres over fifty, an abyssal plain is flatter than anything on land, and the rest has
 * been interpolated between soundings kilometres apart. What the sea does have is depth, which is
 * measured rather than derived, so that is what is drawn.
 *
 * The colour is read off the depth of a band rather than off the list of bands beneath it, so the
 * water at four thousand metres is the same colour wherever and however closely it is met. That is
 * what lets the bands step at the same interval as the isobaths, which widens as the map zooms out:
 * a finer interval samples this ramp more finely, and does not make the sea darker. It is also why
 * the bands are opaque rather than something that tints the water underneath. They nest, so a point
 * in deep water lies inside every shallower band as well, and anything short of opaque would stack
 * them up and colour that point by how many there were.
 *
 * The ramp starts at the water itself, so the shallowest band is continuous with the shelf that
 * carries no band at all, whatever colour a theme has chosen for its sea.
 *
 * And it is narrow. The sea is most of a map of the world, and at the scales it is seen whole the
 * land has little more than its shading to hold the eye: a ramp as deep as the land's whole range
 * of shade makes the abyss the strongest thing on the map, and the continents the gaps around it.
 * The themes keep the abyss a few steps under the water, enough to show a shelf, a ridge and a
 * trench, and leave the contrast to the land.
 */
export default {
    id: 'bathymetry_depth',
    type: 'fill',
    sourceLayer: 'bathymetry',
    layout: {
        // The bands nest, so the deepest has to be painted last to be the one that is seen.
        'fill-sort-key': ['to-number', ['get', 'depth']],
    },
    paint: {
        'fill-color': [
            'interpolate',
            ['linear'],
            ['to-number', ['get', 'depth']],
            0, theme.oceanWaterFillColor,
            1000, theme.bathymetryDepth1000FillColor,
            3000, theme.bathymetryDepth3000FillColor,
            6000, theme.bathymetryDepth6000FillColor,
        ],
        // The bands abut, and antialiasing every shared edge draws a seam along all of them.
        'fill-antialias': false,
    },
};
