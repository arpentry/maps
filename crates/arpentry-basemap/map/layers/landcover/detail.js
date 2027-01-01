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
import {CLASSES, DETAIL_ZOOM, directives} from "./style.js";

/**
 * The land cover of the world at the large scales: the band of detail Overture makes for zooms
 * 8 to 15, drawn as `landcover` is below it, in the same colours. It is a source layer of its
 * own, since a source layer is one collection thinned out level by level, and this is another.
 *
 * Its polygons are a few hundred metres across, 123 million of them over the planet, so the
 * levels below the usual top of a chain merge them, and from there up they are drawn as they
 * are published. They are too many to merge as one collection held in memory, and they are
 * ground, filled and never outlined, so the levels are built a tile at a time (`piecewise`).
 * The tiles are small, two of the level's own across. Land cover is a patchwork of ten classes
 * that merging thins little: a level is over half the size of the one above, where a quarter
 * would keep a tile's load the same, so a tile of a given width in pixels holds twice as much
 * with each level down. On tiles eight across, the level of zoom 10 outgrew 250 GB when it
 * reached the forests; the level of zoom 8 on these holds what zoom 11 held on those.
 */
export default asLayerObject({
    id: 'landcover_detail',
    type: 'fill',
    sourceLayer: 'landcover_detail',
    minzoom: DETAIL_ZOOM,
    sourceQueries: [
        {"minzoom": DETAIL_ZOOM, "maxzoom": 20, "from": "landcover.detail"},
    ],
    generalize: {
        by: 'landcover',
        values: CLASSES,
        bottom: DETAIL_ZOOM,
        piecewise: 1,
        // Its outlines are a raster's steps, which a bevel loses nothing of; and mitred, one
        // of its polygons over Côte d'Ivoire is never offset (`Corners` in
        // `crates/arpentry-generalize/src/merge.rs`).
        corners: 'bevelled',
    },
    paint: {
        'fill-antialias': false,
    },
    filter: ['==', ['geometry-type'], 'Polygon'],
    directives: withSortKeys(directives()),
});
