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
import {asLayerObject, withSortKeys} from "../../utils/utils.js";
import flavor from "../../flavor.js";

export default asLayerObject({
    id: 'waterway_line',
    "type": "line",
    sourceLayer: "waterway",
    sourceQueries: [
        // The rivers from 3, chosen by the length of the river rather than by any rank, which
        // OpenStreetMap does not give one: see the chain below.
        {
            "minzoom": 3, "maxzoom": 10, "from": "waterway",
            "filter": ["==", ["get", "waterway"], "river"]
        },
        {
            "minzoom": 10, "maxzoom": 13, "from": "waterway",
            "filter": ["in", ["get", "waterway"], ["literal", ["river", "stream"]]]
        },
        {"minzoom": 13, "maxzoom": 20, "from": flavor.lines, "filter": ["has", "waterway"]},
    ],
    generalize: {
        kind: 'lines',
        by: 'waterway',
        // Only what a level is read for: the rivers at every level, the streams from 10, where
        // the queries above start reading them. A canal, a ditch and a drain are drawn from 13,
        // by the source itself.
        values: [
            'river',
            'stream'
        ],
        minzoom: {
            'stream': 10
        },
        // A siding is a railway and a dry bed is a waterway; neither is worth generalizing. The
        // tag says whether a watercourse dries up, so it is carried with "no" as often as "yes":
        // testing for its presence would leave out the rivers that are explicitly never dry, and
        // a river tagged intermittent=no would vanish from every generalized level and come back
        // only where the map reads the source itself.
        filter: ['!=', ['get', 'intermittent'], 'yes'],
        // Below 10 the rivers are drawn as a network, as the roads are below 9: the arms of a
        // river within a pixel of one another drawn once, and a river followed through each
        // confluence, so that the Rhine is one line from the Alps to the sea and its tributaries
        // stop where they join it.
        collapse_up_to: 9,
        // A river runs one way, and through a confluence it carries on along the longest way
        // upstream, as a geographer reckons a main stem: the Danube past the Drava, which meets
        // it at the same angle, and never up one tributary and down another.
        flow: 'downstream',
        // A river is then kept for the length of that line. OpenStreetMap gives a river no rank,
        // and its length is the one measure the data holds for every river alike, a name or a
        // relation being as likely on a brook as on the Rhine. The bar is in pixels, so it rises
        // in kilometres as the zoom falls, and it rises in pixels too: 2 from 9 on, 16 at 6, 64
        // at 3. At 3 a river is drawn if it is some 600 kilometres long at the equator, 430 at
        // the latitude of the Alps, which leaves the great rivers of a continent; at 6, if it is
        // 13 kilometres long there, where every river was drawn before and they were a seventh
        // of the tile.
        min_length: [3, 64, 6, 16, 9, 2],
    },
    filter: ['==', ['geometry-type'], 'LineString'],
    layout: {
        'line-cap': 'round',
        'line-join': 'round',
    },
    // Two widths, because a river and a roadside ditch were drawn as the same one-pixel line and
    // the Rhine read as a drain. Both are solid; what separates them is weight, and what separates
    // a watercourse in a culvert from one in the open is the paler colour it has always had.
    directives: withSortKeys([
        {
            "filter": ["all",
                ["!", ["has", "tunnel"]],
                ["in", ["get", "waterway"], ["literal", ["river", "canal"]]]],
            "line-color": theme.waterwayLineColor,
            "line-width-stops": theme.waterwayRiverLineWidth,
        },
        {
            "filter": ["all",
                ["has", "tunnel"],
                ["in", ["get", "waterway"], ["literal", ["river", "canal"]]]],
            "line-color": theme.waterwayTunnelColor,
            "line-width-stops": theme.waterwayRiverLineWidth,
        },
        {
            "filter": ["!", ["has", "tunnel"]],
            "line-color": theme.waterwayLineColor,
            "line-width-stops": theme.waterwayStreamLineWidth,
        },
        {
            "filter": ["has", "tunnel"],
            "line-color": theme.waterwayTunnelColor,
            "line-width-stops": theme.waterwayStreamLineWidth,
        },
    ]),
});
