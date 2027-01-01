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
import point_icon from '../point/icon.js';
import {OVER_THE_ICON} from './circle.js';

/**
 * The icon of what the reader has chosen, in the ink of the disc under it (`selection/circle.js`).
 *
 * The icon is picked by the chain `point/icon.js` picks it by, read from the tags the page gives
 * the mark, so the chosen point keeps the icon the map draws it with and there is one list of
 * icons rather than two. Not that layer's filter, which holds each class back to the zoom its band
 * arrives at: a point chosen from a search is chosen at whatever zoom the reader is at. A point
 * the chain has no icon for, a street or a town, is drawn as the disc alone.
 *
 * Placed over everything and taking no room: a mark that hid the name of the thing it marks would
 * mark it less well.
 */
export default {
    id: 'selection_icon',
    type: 'symbol',
    source: 'selection',
    layout: {
        'icon-image': point_icon.layout['icon-image'],
        'icon-allow-overlap': true,
        'icon-ignore-placement': true,
    },
    paint: {
        'icon-color': theme.selectionInkColor,
        'icon-translate': OVER_THE_ICON,
    },
};
