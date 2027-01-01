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
import flavor from "../../flavor.js";

export default asLayerObject({
    id: 'highway_tunnel_outline',
    sourceLayer: 'highway',
    // Below the hand-over the main roads are drawn by `highway_overview`, bridges and tunnels
    // alike.
    minzoom: HANDOVER_ZOOM,
    sourceQueries: [
        // Below 13 the generalized levels; at 13 the classes worth drawing when they stop being
        // generalized; above it, every highway.
        {"minzoom": 4, "maxzoom": 13, "from": "highway"},
        {
            "minzoom": 13, "maxzoom": 14, "from": "highway",
            "filter": ["in", ["get", "highway"], ["literal", ["motorway", "motorway_link", "primary", "primary_link", "residential", "secondary", "secondary_link", "tertiary", "tertiary_link", "trunk", "trunk_link", "unclassified"]]]
        },
        {"minzoom": 14, "maxzoom": 20, "from": "highway"},
        // The squares and platforms mapped as surfaces, `area=yes`, which the import stores
        // with the other areas and `highway_pedestrian_area` fills.
        {"minzoom": 14, "maxzoom": 20, "from": flavor.areas, "filter": ["has", "highway"]},
    ],
    generalize: {
        kind: 'lines',
        by: 'highway',
        values: [
            'motorway',
            'motorway_link',
            'primary',
            'primary_link',
            'residential',
            'secondary',
            'secondary_link',
            'tertiary',
            'tertiary_link',
            'trunk',
            'trunk_link',
            'unclassified'
        ],
        // The trunks arrive with the motorways. The two classes say how a road is built, not
        // which road it is, and one route changes from one to the other along its way: a
        // United States highway is a motorway round each town and a trunk between them, the
        // Trans-Canada and the highways of Australia and India are trunks for most of their
        // length. Drawn two zooms apart, the motorways alone were the bypasses without the
        // roads they bypass on, a route in dashes across a continent.
        minzoom: {
            'motorway': 4,
            'motorway_link': 9,
            'primary': 6,
            'primary_link': 9,
            'residential': 11,
            'secondary': 9,
            'secondary_link': 9,
            'tertiary': 10,
            'tertiary_link': 10,
            'trunk': 4,
            'trunk_link': 9,
            'unclassified': 11
        },
        // Below 9 the roads are drawn as a network: the two carriageways of a road, less than a
        // pixel apart from there down, are drawn once, and a road is followed through the
        // junctions it runs straight through. A motorway was otherwise two lines in pieces, cut at
        // every interchange: six thousand of them in a tile at zoom 4.
        collapse_up_to: 8,
        // And a road is kept for the length of the route it is on, whatever the class of each
        // stretch, which has to be longer the smaller the scale: 32 pixels at zoom 4, some 160
        // kilometres at the equator and 105 at the latitude of the Alps, 8 at 6, and the 2 kept
        // from 8 on. At 4 and 5 that leaves the long routes of both classes everywhere, the
        // trunk roads that carry a country's traffic where it has no motorway and the motorways
        // where it has, and not the stretches of dual carriageway that national roads in Europe
        // and highways in the eastern United States have here and there along them.
        min_length: [4, 32, 6, 8, 8, 2],
    },
    type: 'line',
    layout: {
        'line-cap': 'square',
        'line-join': 'miter',
    },
    filter: [
        'all',
        ['==', ['geometry-type'], 'LineString'],
        ['==', ['get', 'tunnel'], 'yes'],
    ],
    directives: withSortKeys([
        {
            filter: ['==', ['get', 'highway'], 'motorway'],
            'line-color': theme.highwayMotorwayTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayMotorwayLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'trunk'],
            'line-color': theme.highwayTrunkTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayTrunkLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'primary'],
            'line-color': theme.highwayPrimaryTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayPrimaryLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'secondary'],
            'line-color': theme.highwaySecondaryTunnelOutlineColor,
            'line-gap-width-stops': theme.highwaySecondaryLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'tertiary'],
            'line-color': theme.highwayTertiaryTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayTertiaryLineWidth,
            'line-width': 1,
        },
        {
            // A busway keeps the casing it has in the open. The tunnel and bridge colours are
            // named per road class and there is no busway among them, and a class with no casing
            // at all reads as a gap in the road rather than as a busway.
            filter: ['==', ['get', 'highway'], 'busway'],
            'line-color': theme.highwayBuswayOutlineColor,
            'line-gap-width-stops': theme.highwayBuswayLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'unclassified'],
            'line-color': theme.highwayUnclassifiedTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayUnclassifiedLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'residential'],
            'line-color': theme.highwayResidentialTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayResidentialLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'living_street'],
            'line-color': theme.highwayLivingStreetTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayLivingStreetLineWidth,
            'line-width': 1,
        },
        {
            // The links, beneath the roads they join, so that a link drawn narrower than them
            // ends under them rather than across them.
            filter: ['==', ['get', 'highway'], 'motorway_link'],
            'line-color': theme.highwayMotorwayTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayLinkLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'trunk_link'],
            'line-color': theme.highwayTrunkTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayLinkLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'primary_link'],
            'line-color': theme.highwayPrimaryTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayLinkLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'secondary_link'],
            'line-color': theme.highwaySecondaryTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayLinkLineWidth,
            'line-width': 1,
        },
        {
            filter: ['==', ['get', 'highway'], 'tertiary_link'],
            'line-color': theme.highwayTertiaryTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayLinkLineWidth,
            'line-width': 1,
        },
        {
            filter: ['in', ['get', 'highway'], ['literal', ['service', 'road']]],
            'line-color': theme.highwayServiceTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayServiceLineWidth,
            'line-width': 1,
        },
        {
            filter: [
                'all',
                ['==', ['get', 'highway'], 'pedestrian'],
                ['!=', ['geometry-type'], 'Polygon'],
            ],
            'line-color': theme.highwayPedestrianTunnelOutlineColor,
            'line-gap-width-stops': theme.highwayPedestrianLineWidth,
            'line-width': 1,
        },
    ]),
});
