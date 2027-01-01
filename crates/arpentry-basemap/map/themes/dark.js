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
 * The dark backdrop for a thematic map (see `utils/backdrop.js`): a charcoal ground, the water a
 * step darker, and the roads a few steps lighter, brighter as they rank higher, with the names in a
 * pale grey. Everything is grey, the water and the greens leaning a few units towards their hue.
 *
 * It was the light theme inverted, and a dark map is not a light one turned over. Inverting keeps
 * each difference and reverses its sign, and some of those signs have to stay: a street is lighter
 * than the ground on either map, or the network reads as cracks in it, and water is darker than
 * the land on either, or a lake reads as a clearing. Which side of the ground each role goes on is
 * a decision about what it is, so this states it rather than deriving it.
 */
import {backdrop} from '../utils/backdrop.js';

export default backdrop({
    // Charcoal and not black: a black ground leaves nothing darker to draw the water in.
    land: 'rgb(32, 32, 34)',
    landDim: 'rgb(36, 36, 38)',
    // Whatever is built stands on the light side of the ground, and a building stays a clear step
    // under the street, which in an old town is the only thing between two blocks.
    building: 'rgb(39, 39, 41)',
    buildingOutline: 'rgb(47, 47, 50)',
    paved: 'rgb(37, 37, 39)',
    pavedEdge: 'rgb(44, 44, 47)',

    water: 'rgb(21, 22, 26)',
    waterEdge: 'rgb(44, 47, 53)',
    waterInk: 'rgb(128, 134, 142)',
    depth1000: 'rgb(19, 20, 24)',
    depth3000: 'rgb(17, 18, 22)',
    depth6000: 'rgb(15, 16, 20)',
    isobath: 'rgba(70, 76, 86, 0.3)',
    isobathIndex: 'rgba(70, 76, 86, 0.5)',
    ice: 'rgb(37, 38, 41)',

    green: 'rgb(29, 31, 30)',
    greenDeep: 'rgb(26, 29, 27)',
    greenEdge: 'rgb(40, 44, 41)',
    greenInk: 'rgb(126, 132, 126)',

    // The network, a ramp of greys that brightens with the rank. A casing sits between the fill and
    // the ground, which gives a street its edge where the light map draws a darker one.
    road: 'rgb(50, 50, 53)',
    roadCasing: 'rgb(40, 40, 43)',
    roadCasingMinor: 'rgb(37, 37, 40)',
    roadTunnel: 'rgb(40, 40, 43)',
    roadTunnelCasing: 'rgb(35, 35, 38)',
    tertiary: 'rgb(56, 56, 59)',
    tertiaryCasing: 'rgb(42, 42, 45)',
    tertiaryTunnel: 'rgb(44, 44, 47)',
    secondary: 'rgb(62, 62, 65)',
    secondaryCasing: 'rgb(44, 44, 47)',
    secondaryTunnel: 'rgb(46, 46, 49)',
    primary: 'rgb(70, 70, 73)',
    primaryCasing: 'rgb(46, 46, 49)',
    primaryTunnel: 'rgb(48, 48, 51)',
    trunk: 'rgb(78, 78, 81)',
    trunkCasing: 'rgb(48, 48, 51)',
    trunkTunnel: 'rgb(50, 50, 53)',
    motorway: 'rgb(88, 88, 91)',
    motorwayCasing: 'rgb(50, 50, 53)',
    motorwayTunnel: 'rgb(52, 52, 55)',
    bridgeCasing: 'rgb(28, 28, 30)',
    path: 'rgb(56, 56, 58)',
    rail: 'rgb(64, 64, 67)',
    railUrban: 'rgb(58, 58, 61)',
    railMinor: 'rgb(48, 48, 51)',
    railTunnel: 'rgb(42, 42, 45)',

    line: 'rgb(52, 52, 55)',
    lineFaint: 'rgb(44, 44, 47)',
    boundary: 'rgb(78, 78, 82)',

    // The names, pale and descending by weight, the palest held to 4.5:1 against the halo. They
    // stop short of white, which on this ground glares.
    ink: 'rgb(196, 196, 200)',
    inkTown: 'rgb(180, 180, 184)',
    inkVillage: 'rgb(164, 164, 168)',
    inkMuted: 'rgb(150, 150, 154)',
    inkFaint: 'rgb(136, 136, 140)',
    halo: 'rgba(24, 24, 26, 0.85)',
    icon: 'rgb(110, 110, 114)',

    contour: 'rgba(90, 90, 90, 0.25)',
    contourIndex: 'rgba(100, 100, 100, 0.4)',
    contourInk: 'rgb(136, 136, 140)',
    // The relief. The light falls from the same side as on every other theme, but a whisper of it:
    // `openstreetmap`'s lit slopes add a seventh of white, which on this ground outshone every road in
    // the Alps. The shade carries the relief instead.
    lit1: 'rgba(255, 255, 255, 0.03)',
    lit2: 'rgba(255, 255, 255, 0.015)',
    shade1: 'rgba(0, 0, 0, 0.07)',
    shade2: 'rgba(0, 0, 0, 0.09)',
    shade3: 'rgba(0, 0, 0, 0.11)',
    shade4: 'rgba(0, 0, 0, 0.13)',
});
