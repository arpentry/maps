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
import theme from '../../theme.js';

/**
 * Where a chosen point's disc is centred, in pixels from the point: over its icon rather than on
 * the point. `point/icon.js` stands an icon on its point, twenty pixels tall, and writes the name
 * under it, so a disc centred on the point would cover the top of the name and leave the icon
 * sticking out above it. Centred here it covers the icon whole and leaves the name clear.
 */
export const OVER_THE_ICON = [0, -12];

/**
 * What the reader has chosen, drawn as a disc in a colour nothing else on the map is drawn in,
 * with the icon of what it is on top (`selection/icon.js`). The page sets which point that is, in
 * the `selection` mark; the map says how it looks, in every theme.
 *
 * A circle rather than an icon of its own because a circle takes no part in placing labels: the
 * disc cannot push a name off the map, and no name can hide it.
 */
export default {
    id: 'selection_circle',
    type: 'circle',
    source: 'selection',
    paint: {
        'circle-color': theme.selectionColor,
        'circle-radius': 13,
        'circle-stroke-color': theme.selectionInkColor,
        'circle-stroke-width': 2,
        'circle-translate': OVER_THE_ICON,
    },
};
