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

export default asLayerObject({
    id: 'highway_bridge_line',
    sourceLayer: 'highway',
    // Below the hand-over the main roads are drawn by `highway_overview`, bridges and tunnels
    // alike.
    minzoom: HANDOVER_ZOOM,
    type: 'line',
    layout: {
        'line-cap': 'butt',
        'line-join': 'miter',
    },
    filter: ['all',
        ['==', ['geometry-type'], 'LineString'],
        ['==', ['get', 'bridge'], 'yes']
    ],
    directives: withSortKeys([
        {
            filter: [
                'all',
                ['==', ['get', 'highway'], 'pedestrian'],
                ['!=', ['get', 'area'], 'yes'],
            ],
            'line-color': theme.highwayPedestrianBridgeLineColor,
            'line-width-stops': theme.highwayPedestrianLineWidth,
        },
        {
            // Everything that is walked, ridden or cycled rather than driven, in one colour. Four
            // hues on a line half a pixel wide told four things apart that the eye reads as one,
            // and one of them was a saturated blue that outshouted the motorway beside it.
            filter: [
                'any',
                [
                    'in',
                    ['get', 'highway'],
                    ['literal', ['bridleway', 'crossing', 'cycleway', 'path', 'sidewalk',
                        'steps']],
                ],
                [
                    'all',
                    ['==', ['get', 'highway'], 'footway'],
                    ['!=', ['get', 'access'], 'private'],
                ],
            ],
            'line-color': theme.highwayPathLineColor,
            'line-width-stops': theme.highwayMinorLineWidth,
        },
        {
            filter: ['all', ['==', ['get', 'highway'], 'track']],
            'line-color': theme.highwayTrackBridgeLineColor,
            'line-width-stops': theme.highwayMinorLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'motorway'],
            'line-color': theme.highwayMotorwayBridgeLineColor,
            'line-width-stops': theme.highwayMotorwayLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'trunk'],
            'line-color': theme.highwayTrunkBridgeLineColor,
            'line-width-stops': theme.highwayTrunkLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'primary'],
            'line-color': theme.highwayPrimaryBridgeLineColor,
            'line-width-stops': theme.highwayPrimaryLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'secondary'],
            'line-color': theme.highwaySecondaryBridgeLineColor,
            'line-width-stops': theme.highwaySecondaryLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'tertiary'],
            'line-color': theme.highwayTertiaryBridgeLineColor,
            'line-width-stops': theme.highwayTertiaryLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'busway'],
            'line-color': theme.highwayBuswayLineColor,
            'line-width-stops': theme.highwayBuswayLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'unclassified'],
            'line-color': theme.highwayLineUnclassifiedBridgeLineColor,
            'line-width-stops': theme.highwayUnclassifiedLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'residential'],
            'line-color': theme.highwayResidentialBridgeLineColor,
            'line-width-stops': theme.highwayResidentialLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'living_street'],
            'line-color': theme.highwayLivingStreetBridgeLineColor,
            'line-width-stops': theme.highwayLivingStreetLineWidth,
        },
        {
            // The links, beneath the roads they join, so that a link drawn narrower than them
            // ends under them rather than across them.
            filter: ['==', ['get', 'highway'], 'motorway_link'],
            'line-color': theme.highwayMotorwayBridgeLineColor,
            'line-width-stops': theme.highwayLinkLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'trunk_link'],
            'line-color': theme.highwayTrunkBridgeLineColor,
            'line-width-stops': theme.highwayLinkLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'primary_link'],
            'line-color': theme.highwayPrimaryBridgeLineColor,
            'line-width-stops': theme.highwayLinkLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'secondary_link'],
            'line-color': theme.highwaySecondaryBridgeLineColor,
            'line-width-stops': theme.highwayLinkLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'tertiary_link'],
            'line-color': theme.highwayTertiaryBridgeLineColor,
            'line-width-stops': theme.highwayLinkLineWidth,
        },
        {
            filter: ['in', ['get', 'highway'], ['literal', ['service', 'road']]],
            'line-color': theme.highwayServiceBridgeLineColor,
            'line-width-stops': theme.highwayServiceLineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'raceway'],
            'line-color': theme.highwayRacewayBridgeLineColor,
            'line-width-stops': theme.highwayRacewayLineWidth,
        },
    ]),
});
