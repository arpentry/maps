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

/**
 * The map: how it presents itself, where its tiles come from, and its layers in the order they are
 * painted. `arpentry-basemap` evaluates it and derives `style.json` and `tileset.json` from what it
 * exports. The modules come from the Java project's basemap, with the layers reading the
 * collections this crate's import and recipes write instead of the views of a database.
 *
 * The document has three parts and every property belongs to exactly one of them. How the map
 * presents itself is the style specification's own vocabulary, spelled its way. Where its tiles
 * come from is `source`, which is that specification's vector source, and what the page marks over
 * them is `marks`. What the relief is traced from is `terrain` and `bathymetry`, which the browser
 * never sees. Then the layers.
 *
 * A layer says how it is drawn and, for one layer per source layer, which collections its features
 * are read from (`sourceQueries`, each over a range of zooms, with a filter where the collection
 * holds more than the layer draws);
 * everything else is worked out. Every layer reads the one source, so no layer names it, except the
 * few that draw a mark and name that. The attributes the tiles carry are read off the layers that
 * use them, per zoom level, so adding a directive that reads a new tag is all it takes to make the
 * tiles carry it. An attribute nothing draws with leaves no such trace, and is the one thing a layer
 * states outright, as `attributes`.
 *
 * A layer module lives at `layers/<topic>/<name>.js`, is imported under the two joined by an
 * underscore, and gives its layer that same name as its id, so a name can be read off a path and a
 * path off a name. The id is the handle everything outside this map holds the layer by, from
 * `setPaintProperty` to the `beforeId` someone inserts a layer of their own at, so it is fixed by
 * the module rather than chosen. A module named
 * `style.js` is the only layer its topic has and takes the topic alone as its name.
 */
import config from "./config.js";
import flavor from "./flavor.js";

import background from "./layers/background/style.js";
import landcover from "./layers/landcover/style.js";
import landcover_detail from "./layers/landcover/detail.js";
import canopy_fill from "./layers/canopy/fill.js";
import icesheet from "./layers/icesheet/style.js";
import power_plant from "./layers/power/plant.js";
import aeroway_fill from "./layers/aeroway/fill.js";
import landuse_background from "./layers/landuse/background.js";
import leisure_background from "./layers/leisure/background.js";
import amenity_background from "./layers/amenity/background.js";
import natural_background from "./layers/natural/background.js";
import landuse_overlay from "./layers/landuse/overlay.js";
import natural_overlay from "./layers/natural/overlay.js";
import amenity_overlay from "./layers/amenity/overlay.js";
import leisure_overlay from "./layers/leisure/overlay.js";
import ocean_overlay from "./layers/ocean/overlay.js";
import terrain_hillshade from "./layers/terrain/hillshade.js";
import terrain_contour from "./layers/terrain/contour.js";
import terrain_contour_label from "./layers/terrain/contour_label.js";
import bathymetry_depth from "./layers/bathymetry/depth.js";
import bathymetry_isobath from "./layers/bathymetry/isobath.js";
import bathymetry_isobath_label from "./layers/bathymetry/isobath_label.js";
import natural_line from "./layers/natural/line.js";
import barrier_line from "./layers/barrier/line.js";
import waterway_line from "./layers/waterway/line.js";
import waterway_area from "./layers/waterway/area.js";
import man_made_bridge from "./layers/man_made/bridge.js";
import man_made_pier_line from "./layers/man_made/pier_line.js";
import man_made_pier_label from "./layers/man_made/pier_label.js";
import amenity_fountain from "./layers/amenity/fountain.js";
import railway_tunnel from "./layers/railway/tunnel.js";
import highway_tunnel_outline from "./layers/highway/tunnel_outline.js";
import highway_tunnel_line from "./layers/highway/tunnel_line.js";
import building_fill from "./layers/building/fill.js";
import building_number from "./layers/building/number.js";
import building_extrusion from "./layers/building/extrusion.js";
import highway_construction_line from "./layers/highway/construction_line.js";
import highway_pedestrian_area from "./layers/highway/pedestrian_area.js";
import highway_outline from "./layers/highway/outline.js";
import highway_line from "./layers/highway/line.js";
import highway_overview from "./layers/highway/overview.js";
import railway_line from "./layers/railway/line.js";
import attraction_line from "./layers/attraction/line.js";
import highway_bridge_outline from "./layers/highway/bridge_outline.js";
import highway_bridge_line from "./layers/highway/bridge_line.js";
import highway_oneway from "./layers/highway/oneway.js";
import highway_label from "./layers/highway/label.js";
import aeroway_line from "./layers/aeroway/line.js";
import route_ferry from "./layers/route/ferry.js";
import aerialway_line from "./layers/aerialway/line.js";
import aerialway_circle from "./layers/aerialway/circle.js";
import power_cable from "./layers/power/cable.js";
import power_tower from "./layers/power/tower.js";
import natural_tree from "./layers/natural/tree.js";
import natural_trunk from "./layers/natural/trunk.js";
import leisure_line from "./layers/leisure/line.js";
import tourism_fill from "./layers/tourism/fill.js";
import boundary_line from "./layers/boundary/line.js";
import landuse_label from "./layers/landuse/label.js";
import natural_label from "./layers/natural/label.js";
import leisure_label from "./layers/leisure/label.js";
import waterway_label from "./layers/waterway/label.js";
import point_icon from "./layers/point/icon.js";
import point_summit from "./layers/point/summit.js";
import point_sea from "./layers/point/sea.js";
import point_region from "./layers/point/region.js";
import point_place from "./layers/point/place.js";
import point_city from "./layers/point/city.js";
import point_country_label from "./layers/point/country_label.js";
import point_ocean from "./layers/point/ocean.js";
import point_continent from "./layers/point/continent.js";
import selection_circle from "./layers/selection/circle.js";
import selection_icon from "./layers/selection/icon.js";

export default {
    // How the map presents itself. These are the style specification's own properties, and they
    // are written out to the style unchanged.
    name: flavor.title,
    center: config.center,
    zoom: config.zoom,
    // On the host the tiles are on, from the files in `assets/` beside this document: whatever
    // serves the tiles serves these with them, from the same origin.
    sprite: `${config.host}/assets/icons/icons`,
    glyphs: `${config.host}/assets/fonts/{fontstack}/{range}.pbf`,
    // From afar the world is a globe, on which Greenland is the size of Greenland, eased into Web
    // Mercator between zoom 5 and 6: Mercator only once the map shows a region, where its growth
    // with latitude is slight and its true angles are what a road map is read by. That is where
    // Jenny's adaptive composite projections (2012) hand over to it and where Mapbox's globe does.
    // It is also where the land cover, the main roads and the ice hand over to OpenStreetMap's,
    // which MapLibre's easing obliges to meet a tenth of a zoom early: see `HANDOVER_DRAWN` in
    // `layers/landcover/style.js`.
    // The sky is the air at the globe's edge, lit by the sun; the rest of it is left transparent,
    // so whatever the map is drawn on shows as the space around the globe.
    projection: {
        type: ["interpolate", ["linear"], ["zoom"], 5, "vertical-perspective", 6, "mercator"],
    },
    sky: {
        "sky-color": "transparent",
        "horizon-color": "transparent",
        "fog-color": "transparent",
        "atmosphere-blend": 1,
    },

    // The tiles the layers read, described the way the style specification describes a vector
    // source. There is one, and every layer reads it, so no layer names it. The relief and the
    // contours travel in it too, traced from the elevation declared below.
    source: {
        url: `${config.host}/tiles.json`,
        tiles: [`${config.host}/tiles/{z}/{x}/{y}.mvt`],
        bounds: config.bounds,
        minzoom: 0,
        maxzoom: 16,
        // What the flavor is drawn from, and what each of those asks to be told.
        attribution: flavor.attribution,
    },

    // The relief of the land, read from tiles traced earlier rather than from elevation. Not a
    // second source: the tiles above carry the shading and the contours beside the other layers,
    // so a place arrives once, with its roads. A map that declares no terrain has none. Drawn from
    // zoom 0, where the map draws few roads and fewer names and the shading is what gives a
    // continent its shape: the tracer exaggerates it the more, the farther apart its samples are
    // on the ground, so that the ranges read at a scale that averages away their valleys. As deep
    // as the archive was written.
    terrain: {
        tiles: config.terrain,
        attribution: '\u00a9 <a href="https://mapterhorn.com/">Mapterhorn</a>',
    },

    // The relief of the sea floor. The same block for the other half of the world, declared apart
    // because it is a different survey published as a different grid, and traced into its own
    // archive. Drawn from zoom 0 like the land's, and quieter than it: see `bathymetry/depth.js`.
    bathymetry: {
        tiles: config.bathymetry,
        attribution: '\u00a9 <a href="https://www.gebco.net/">GEBCO</a>',
    },

    // What the page marks over the tiles, which the tiles know nothing of: `selection` is what the
    // reader has chosen, by a search or a click. Each is an empty source in the style, which the
    // page fills as the reader chooses; the layers that name one as their `source` draw it.
    marks: ["selection"],

    // The layers, bottom to top. The list is ordered, because paint order is global and this map
    // interleaves its subjects: every background is drawn before any overlay, and tunnels,
    // buildings, roads and bridges stack in that sequence whichever subject they belong to.
    layers: [
        background,
        // The ground as a satellite saw it, in the flavor that has one, and the ice of Antarctica
        // above it, under everything mapped on them.
        ...(flavor.landcover ? [landcover, landcover_detail] : []),
        icesheet,
        power_plant,
        aeroway_fill,
        landuse_background,
        leisure_background,
        amenity_background,
        natural_background,
        landuse_overlay,
        natural_overlay,
        amenity_overlay,
        leisure_overlay,
        tourism_fill,
        // The trees over every ground, whatever it is mapped as, and under the relief like it,
        // in the flavor that has a canopy.
        ...(flavor.canopy ? [canopy_fill] : []),
        // The relief and the contours shade the land cover drawn above, and are covered in turn by
        // the water and by everything linear: a road is not shaded and a lake has no contours.
        terrain_hillshade,
        terrain_contour,
        // The rivers over the relief, and the water they flow in over them: a river is drawn as
        // a line where it is narrower than its area, and is not a line across a lake or the sea.
        waterway_line,
        waterway_area,
        ocean_overlay,
        // And the sea floor after the water rather than before it. The water is an opaque fill,
        // so what it covers is not seen; here it is the surface being described.
        bathymetry_depth,
        bathymetry_isobath,
        natural_line,
        barrier_line,
        man_made_bridge,
        man_made_pier_line,
        man_made_pier_label,
        amenity_fountain,
        railway_tunnel,
        highway_tunnel_outline,
        highway_tunnel_line,
        building_fill,
        building_number,
        highway_construction_line,
        highway_pedestrian_area,
        highway_outline,
        highway_line,
        highway_overview,
        railway_line,
        attraction_line,
        highway_bridge_outline,
        highway_bridge_line,
        // The buildings stood up, when a page shows them, over every road and bridge: MapLibre
        // draws them in a pass of their own and lays the result here, so whatever comes after is
        // painted over them however near the ground it is, and whatever comes before is hidden
        // behind them. The arrows and the names after them stay legible; a tree or a cable drawn
        // over a wall is the lesser fault.
        building_extrusion,
        // Below the street names, which is what decides the collisions between them: a symbol in a
        // layer drawn later is placed first and keeps the space. An arrow says something about a
        // street the reader has already found by its name, so it is the arrow that gives way.
        highway_oneway,
        highway_label,
        aeroway_line,
        route_ferry,
        aerialway_line,
        aerialway_circle,
        power_cable,
        power_tower,
        natural_tree,
        natural_trunk,
        leisure_line,
        boundary_line,
        // Among the labels, and first, so that a place name or a river wins where they compete.
        bathymetry_isobath_label,
        terrain_contour_label,
        landuse_label,
        natural_label,
        leisure_label,
        waterway_label,
        point_icon,
        point_summit,
        // The names of places, the least of them first: where two names want the same room,
        // the one in the later layer is placed first and keeps it. So a continent wins over a
        // country, a country over a city, a city over a division of its country, and any name
        // on land over a sea's.
        point_sea,
        point_region,
        point_place,
        point_city,
        point_country_label,
        point_ocean,
        point_continent,
        // Over everything, the names of countries included: it is what the reader is looking at.
        selection_circle,
        selection_icon,
    ],
};
