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
import theme from "../../theme.js";

/**
 * The zoom at which the land hands over from the land cover of the world, below it, to the areas
 * of OpenStreetMap, from it up.
 *
 * Below it the map is of a continent or of the world, and the land is what covers it, from one
 * survey of the whole planet: ESA's WorldCover, as Overture Maps draws it for the small scales.
 * OpenStreetMap's areas are what mappers have been to: drawn at that scale they showed Europe's
 * farmland and Canada's imports, and left most of Africa and Asia bare. From this zoom up, where a
 * country fills the screen, they are the better map, and `landuse_background`,
 * `natural_background`, `leisure_background` and `amenity_background` start here. So do the
 * cased roads, which take over from the main roads `highway_overview` draws below it, and the
 * ice sheet, which takes Antarctica's ice over from the land cover's.
 */
export const HANDOVER_ZOOM = 6;

/**
 * The zoom the layers whose tiles begin at `HANDOVER_ZOOM` are drawn from: earlier than their
 * tiles, so that they are drawn wherever their tiles are.
 *
 * MapLibre eases the globe into Web Mercator up to this zoom (`map.js`), and in the last tenth of
 * a zoom before it already draws the middle of the screen from the tiles of `HANDOVER_ZOOM`, at
 * zoom 5.92 at the latitude of the Alps and at the equator alike. It builds a tile with the layers
 * whose zooms hold the tile's, and draws them where they hold the map's, so a layer that starts at
 * this zoom was built into those tiles and not yet drawn, and one that stops at it was not built
 * into them: the middle of the screen lost its land, its roads and Antarctica's ice just before
 * the hand-over. A layer drawn from half a zoom earlier draws whatever its tiles hold, and the
 * tiles below `HANDOVER_ZOOM` hold none of what it draws. The roads are one source on both sides
 * of the hand-over, so `highway_overview` is the one that reaches into the tiles of this zoom.
 */
export const HANDOVER_DRAWN = HANDOVER_ZOOM - 0.5;

/**
 * The zoom from which the land cover is drawn from the band of detail Overture makes for the
 * large scales (`layers/landcover/detail.js`), and below which it is drawn from the band it
 * makes for the small ones: the two are published for zooms 0 to 7 and 8 to 15.
 */
export const DETAIL_ZOOM = 8;

/** The classes of Overture's `land_cover` the map draws. */
export const CLASSES = ['forest', 'shrub', 'grass', 'crop', 'urban', 'barren', 'snow', 'wetland', 'mangrove', 'moss'];

/**
 * The land cover of the world at the small scales: the classes of Overture's `land_cover`
 * (`src/lib.rs`), each drawn in the colour the map gives the same ground when OpenStreetMap maps
 * it, so that the land keeps its colours where mapped areas are drawn over it.
 *
 * It is the ground at every zoom, under whatever is mapped. Below `HANDOVER_ZOOM` it is all the
 * land there is; from there up OpenStreetMap's areas are drawn over it, and where no one has
 * mapped any, which is most of the world, the ground is still what a satellite saw rather than
 * bare: stopped at the hand-over, as it once was, the llanos went from grass to nothing between
 * zooms 5 and 6, and the forest south of them ended on the line where its mapping does.
 *
 * The polygons Overture publishes for the small scales are a few tens of kilometres across, which
 * is under a pixel at zoom 1, so every level merges: below the usual floor of the chains, where a
 * merge would span a continent, because the boreal forest is one.
 */
export default asLayerObject({
    id: 'landcover',
    type: 'fill',
    sourceLayer: 'landcover',
    maxzoom: DETAIL_ZOOM,
    sourceQueries: [
        {"minzoom": 1, "maxzoom": DETAIL_ZOOM, "from": "landcover"},
    ],
    generalize: {
        by: 'landcover',
        values: CLASSES,
        top: DETAIL_ZOOM - 1,
        merge_down_to: 1,
    },
    paint: {
        'fill-antialias': false,
    },
    filter: ['==', ['geometry-type'], 'Polygon'],
    directives: withSortKeys(directives()),
});

/** How each class is drawn, at every scale. */
export function directives() {
    return [
    {
        filter: ['==', ['get', 'landcover'], 'forest'],
        'fill-color': theme.naturalWoodBackgroundFillColor,
    },
    {
        filter: ['==', ['get', 'landcover'], 'shrub'],
        'fill-color': theme.naturalScrubOverlayFillColor,
    },
    {
        filter: ['==', ['get', 'landcover'], 'grass'],
        'fill-color': theme.naturalGrasslandBackgroundFillColor,
    },
    {
        filter: ['==', ['get', 'landcover'], 'moss'],
        'fill-color': theme.naturalHeathBackgroundFillColor,
    },
    {
        filter: ['==', ['get', 'landcover'], 'crop'],
        'fill-color': theme.landuseFarmlandBackgroundFillColor,
    },
    {
        filter: ['==', ['get', 'landcover'], 'urban'],
        'fill-color': theme.landuseResidentialBackgroundFillColor,
    },
    {
        // Bare or sparsely vegetated ground, which at this scale is the deserts.
        filter: ['==', ['get', 'landcover'], 'barren'],
        'fill-color': theme.naturalSandOverlayFillColor,
    },
    {
        filter: ['in', ['get', 'landcover'], ['literal', ['wetland', 'mangrove']]],
        'fill-color': theme.naturalWetlandOverlayFillColor,
    },
    {
        filter: ['==', ['get', 'landcover'], 'snow'],
        'fill-color': theme.naturalGlacierBackgroundFillColor,
    },
    ];
}
