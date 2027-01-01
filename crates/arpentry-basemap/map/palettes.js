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
 * How the palettes for a reader with a colour vision deficiency are made from `openstreetmap`.
 *
 * `adaptPalette` measures a whole palette against a model of the reader's eye a few dozen times,
 * which takes seconds in the engine the map is evaluated by, so `themes/` holds the eight written
 * out and no layer imports this. The last argument is how far apart in lightness the colours an eye
 * confuses are pushed, chosen by looking at the map it makes. How many distinctions a reader loses,
 * which each header states, is counted by `lostDistinctions` in `utils/vision.js`.
 *
 * `tests/themes.rs` holds the eight against this, and names the colour to write when
 * `openstreetmap` changes one of its own.
 */
import openstreetmap from './themes/openstreetmap.js';
import {adaptPalette, ANOMALY, DICHROMACY} from './utils/vision.js';

export default {
    achromatomaly: adaptPalette(openstreetmap, 'achromat', ANOMALY),
    achromatopsia: adaptPalette(openstreetmap, 'achromat', DICHROMACY),
    deuteranomaly: adaptPalette(openstreetmap, 'deutan', ANOMALY, [4]),
    deuteranopia: adaptPalette(openstreetmap, 'deutan', DICHROMACY, [2.5]),
    protanomaly: adaptPalette(openstreetmap, 'protan', ANOMALY, [2.5]),
    protanopia: adaptPalette(openstreetmap, 'protan', DICHROMACY, [2.5]),
    tritanomaly: adaptPalette(openstreetmap, 'tritan', ANOMALY, [2.5]),
    tritanopia: adaptPalette(openstreetmap, 'tritan', DICHROMACY, [4]),
};
