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
 * What the map is drawn from: OpenStreetMap, or what Overture Maps publishes.
 *
 * The two flavors are one document. Its layers read the same tags whichever it is, since the
 * recipes of the Overture flavor tag Overture's features as OpenStreetMap tags them, so a flavor
 * is no more than what is said here: the name the map presents itself under, the collections the
 * layers that read every point, line or area read them from, what the flavor draws that the
 * other does not, and whether it says which tracks of a railway are sidings.
 *
 * Set `ARPENTRY_FLAVOR` to `overture` to build the Overture flavor; the recipes read the same
 * variable, so the collections derived are the ones the document asks for.
 *
 *     ARPENTRY_FLAVOR=overture arpentry-basemap serve map/map.js data
 */
const flavors = {
    openstreetmap: {
        name: 'openstreetmap',
        title: 'Arpentry OpenStreetMap',
        points: 'osm.points',
        lines: 'osm.lines',
        areas: 'osm.areas',
        // Nothing but OpenStreetMap on the land: below the zoom its ground is drawn from, the
        // land is bare, and a tree is drawn where one is mapped.
        landcover: false,
        canopy: false,
        // A siding is tagged as one, and left out of the railway of the small scales by it.
        sidings: true,
        attribution: '© <a href="https://www.openstreetmap.org/">OpenStreetMap</a>',
    },
    overture: {
        name: 'overture',
        title: 'Arpentry Overture',
        points: 'tagged.points',
        lines: 'tagged.lines',
        areas: 'tagged.areas',
        landcover: true,
        canopy: true,
        // Overture says a track's gauge and not its use, so nothing tells a yard's twenty
        // tracks from the main line through it: the small scales draw them as a network
        // instead, once what runs beside a longer line (`layers/railway/tunnel.js`).
        sidings: false,
        // Overture's themes carry the licences of what they are made from, and it asks for its
        // own name beside theirs. The land cover is drawn from WorldCover, whose licence
        // (CC BY 4.0) asks for its sentence as it is written; the canopy is Meta and WRI's, under
        // the same licence, which asks for its authors and for the owner of the imagery it was
        // read from.
        attribution: '© <a href="https://overturemaps.org/">Overture Maps Foundation</a>'
            + ' © <a href="https://www.openstreetmap.org/">OpenStreetMap</a>'
            + ' © <a href="https://esa-worldcover.org/">ESA WorldCover project 2020</a>'
            + ' / Contains modified Copernicus Sentinel data (2020) processed by ESA WorldCover consortium'
            + ' © <a href="https://registry.opendata.aws/dataforgood-fb-forestsv2/">Meta and World Resources Institute</a>'
            + ' canopy height / Source imagery © Vantor',
    },
};

/**
 * The program exposes the process environment to the modules as a global `env` object. It is
 * absent where nothing provides it, and the map is then the OpenStreetMap flavor, as the recipes
 * are when the variable is unset.
 */
function selected() {
    if (typeof env !== 'undefined' && env && env.ARPENTRY_FLAVOR) {
        return env.ARPENTRY_FLAVOR;
    }
    return 'openstreetmap';
}

const name = selected();

if (!Object.prototype.hasOwnProperty.call(flavors, name)) {
    throw new Error(
        `Unknown flavor '${name}'. Set ARPENTRY_FLAVOR to one of: ${Object.keys(flavors).sort().join(', ')}.`,
    );
}

export default flavors[name];
