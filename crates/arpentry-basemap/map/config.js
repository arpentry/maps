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
export default {
    "host": "http://localhost:9000",
    // The relief of the land and of the sea floor, each traced once from elevation into an archive
    // of vector tiles and read back rather than traced again on every request; the elevation they
    // were traced from is needed to write them and not to serve them. Each is a path relative to
    // this directory -- the data directory beside it, where the collections are -- and how deep
    // each one goes is read from the archive, so a deeper one is all it takes.
    "terrain": "../data/terrain.pmtiles",
    "bathymetry": "../data/bathymetry.pmtiles",
    "center": [0, 0],
    "bounds": [-180, -85, 180, 85],
    "zoom": 2,
}