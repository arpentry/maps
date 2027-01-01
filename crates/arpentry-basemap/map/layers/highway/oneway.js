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
 * Which way a one-way street runs, as arrows set along it.
 *
 * From zoom 16, which is where this map becomes a street map. Every road width in the theme tops
 * out at 16, the names of the minor streets arrive at 16, and the points arrive at 16; below that
 * the map is a map of a district, and the direction of a particular street is not a thing a reader
 * of a district is asking. Two zooms lower it would also be unreadable and in the way: a
 * residential street is 2.5 pixels wide at 14 against 3 at 16, and 14 and 15 are the zooms where
 * the road names are being placed. An arrow and a name want the same piece of a line, and the name
 * is what a reader is hunting for.
 *
 * The tiles agree. The attributes a tile carries are the ones the style reads at that zoom, so
 * drawing from 16 puts `oneway` in the z16 tiles and no others; the source stops at 16, so that
 * same tile serves every zoom past it and the arrows go on working to the bottom of the map for
 * nothing further. It is not a large sum either way -- on the z16 tile over the old town of Zurich
 * the tag costs 86 bytes gzipped against 8.8 KB of highways, and reaching down to 14 would spend
 * a little over twice that across the three levels it would then be carried in -- which is why the
 * zoom is chosen on what the reader can use rather than on the bytes.
 *
 * Not on the motorways. A motorway is one-way by its classification and not by its tagging: 99.3
 * percent of them carry the tag here, and a router assumes it whether or not it is there, so the
 * arrow repeats what the reader already has from the colour of the line. The repetition is not
 * cheap -- motorways and their ramps are two fifths of the one-way length on this map, and so two
 * fifths of the arrows, spent on the one class where the answer was never in doubt. What is given
 * up is which of a pair of carriageways runs which way, and that is a question answered by a ramp
 * and a sign rather than by a street map at this zoom. The hundred-odd ways tagged `oneway=no` on
 * a motorway now read as one-way, which is the default a router would have applied to them anyway.
 *
 * The line is drawn at what the classification implies rather than at what the counts happen to
 * say, so that it holds as the data changes. `trunk_link` is one-way 95 percent of the time and
 * keeps its arrows; `trunk` is one-way 53 percent of the time and keeps them most of all, being a
 * dual carriageway and an ordinary two-way road under a single name, and the closest thing on the
 * map to a coin flip.
 *
 * One layer covers the road, its bridges and its tunnels, where the line and the outline need
 * three apiece. Those three exist because a casing has to be painted under the roads around it and
 * over the ground beneath it, and a bridge and a tunnel sit at different heights in that stack; an
 * arrow is drawn on top of the finished roadway whichever of the three carries it.
 */

/** The values of `oneway` that mean the way is one-way, and those that reverse it. */
const FORWARD = ['yes', '1', 'true'];
const BACKWARD = ['-1', 'reverse'];

/** The classes whose direction the classification already implies, and which go unmarked. */
const IMPLIED = ['motorway', 'motorway_link'];

export default {
    id: 'highway_oneway',
    type: 'symbol',
    sourceLayer: 'highway',
    minzoom: 16,
    filter: [
        'all',
        ['==', ['geometry-type'], 'LineString'],
        ['in', ['get', 'oneway'], ['literal', [...FORWARD, ...BACKWARD]]],
        ['!', ['in', ['get', 'highway'], ['literal', IMPLIED]]],
    ],
    layout: {
        'symbol-placement': 'line',
        // The arrows are spaced closer than the 250 pixels a symbol layer spaces itself at, which
        // is not a matter of taste: a line shorter than half the spacing gets no anchor at all,
        // and half the one-way ways in the extract are under 57 pixels long at zoom 16. At 250 the
        // arrows would land on the avenues and miss the one-way lanes of an old town, which are
        // the streets the reader cannot guess. This is about one arrow per city block.
        'symbol-spacing': 120,
        // An arrow rather than a rotation. A line-placed icon is already turned to follow its
        // line, so the direction is said by which of the two images is set, and `oneway=-1` is a
        // way drawn against its own direction of travel rather than a separate case to style. An
        // icon is never flipped upright the way text is, so a westward street keeps its arrow.
        // An icon rather than the font's `→`, which is a hairline off its own centre: this one
        // is solid and centred, so it sits on the centre line with no offset.
        'icon-image': ['match', ['get', 'oneway'], BACKWARD, 'oneway-reverse', 'oneway'],
        // 18 by 7.5 pixels, about the length of three letters of a street name.
        'icon-size': 1.5,
    },
    paint: {
        // Lighter than a street name, and haloed like one. The arrow is a mark on a road the
        // reader has already found, so it has to be legible over a white residential street and an
        // orange trunk road alike without taking the eye off the names above it. The sprite's
        // arrows are signed distance fields, so they take a colour and a halo as a glyph does.
        'icon-color': theme.highwayOnewayIconColor,
        'icon-halo-color': theme.highwayOnewayIconHaloColor,
        'icon-halo-width': 1.5,
    },
}
