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
    id: 'highway_outline',
    sourceLayer: 'highway',
    type: 'line',
    // Below the hand-over the main roads are drawn by `highway_overview`, and nothing else is
    // drawn yet.
    minzoom: HANDOVER_ZOOM,
    layout: {
        'line-cap': 'round',
        'line-join': 'round',
    },
    filter: [
        'all',
        ['==', ['geometry-type'], 'LineString'],
        ['!=', ['get', 'bridge'], 'yes'],
        ['!=', ['get', 'tunnel'], 'yes'],
    ],
    directives: withSortKeys([
        {
            filter: ['==', ['get', 'highway'], 'motorway'],
            'line-color': theme.highwayMotorwayOutlineColor,
            'line-gap-width-stops': theme.highwayMotorwayLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'trunk'],
            'line-color': theme.highwayTrunkOutlineColor,
            'line-gap-width-stops': theme.highwayTrunkLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'primary'],
            'line-color': theme.highwayPrimaryOutlineColor,
            'line-gap-width-stops': theme.highwayPrimaryLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'secondary'],
            'line-color': theme.highwaySecondaryOutlineColor,
            'line-gap-width-stops': theme.highwaySecondaryLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'tertiary'],
            'line-color': theme.highwayTertiaryOutlineColor,
            'line-gap-width-stops': theme.highwayTertiaryLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'busway'],
            'line-color': theme.highwayBuswayOutlineColor,
            'line-gap-width-stops': theme.highwayBuswayLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'unclassified'],
            'line-color': theme.highwayUnclassifiedOutlineColor,
            'line-gap-width-stops': theme.highwayUnclassifiedLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'residential'],
            'line-color': theme.highwayResidentialOutlineColor,
            'line-gap-width-stops': theme.highwayResidentialLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'living_street'],
            'line-color': theme.highwayLivingStreetOutlineColor,
            'line-gap-width-stops': theme.highwayLivingStreetLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            // The links, beneath the roads they join, so that a link drawn narrower than them
            // ends under them rather than across them.
            filter: ['==', ['get', 'highway'], 'motorway_link'],
            'line-color': theme.highwayMotorwayOutlineColor,
            'line-gap-width-stops': theme.highwayLinkLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'trunk_link'],
            'line-color': theme.highwayTrunkOutlineColor,
            'line-gap-width-stops': theme.highwayLinkLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'primary_link'],
            'line-color': theme.highwayPrimaryOutlineColor,
            'line-gap-width-stops': theme.highwayLinkLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'secondary_link'],
            'line-color': theme.highwaySecondaryOutlineColor,
            'line-gap-width-stops': theme.highwayLinkLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['==', ['get', 'highway'], 'tertiary_link'],
            'line-color': theme.highwayTertiaryOutlineColor,
            'line-gap-width-stops': theme.highwayLinkLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: ['in', ['get', 'highway'], ['literal', ['service', 'road']]],
            'line-color': theme.highwayServiceOutlineColor,
            'line-gap-width-stops': theme.highwayServiceLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
        {
            filter: [
                'all',
                ['==', ['get', 'highway'], 'pedestrian'],
                ['!=', ['get', 'area'], 'yes'],
            ],
            'line-color': theme.highwayPedestrianOutlineColor,
            'line-gap-width-stops': theme.highwayPedestrianLineWidth,
            'line-width-stops': theme.highwayOutlineWidth,
        },
    ]),
});
