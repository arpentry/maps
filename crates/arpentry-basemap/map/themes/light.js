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
 * The light backdrop for a thematic map (see `utils/backdrop.js`): a near-white ground, the water a
 * cool grey a step under it, the green country a step under that, and roads in white over faint
 * casings. Everything is grey. The water and the greens lean a few units towards their hue, which
 * is enough to name them next to one another and too little to be mistaken for a class in a legend.
 *
 * It was `openstreetmap` drained to grey, which is what this map is for and the wrong way to make
 * it: grey keeps a colour's luminance, and those luminances were chosen for their hues,
 * so the lake came out darker than a building and a forest heavier than a motorway. Here each
 * lightness is chosen for the role, and the only strong values on the map are the names.
 */
import {backdrop} from '../utils/backdrop.js';

export default backdrop({
    land: 'rgb(248, 248, 247)',
    landDim: 'rgb(242, 242, 241)',
    // A building is a step under the ground and its edge another, so that a town reads as a
    // texture at 13 and as blocks at 16 without greying the data drawn over it.
    building: 'rgb(236, 236, 235)',
    buildingOutline: 'rgb(222, 222, 221)',
    paved: 'rgb(240, 240, 239)',
    pavedEdge: 'rgb(228, 228, 227)',

    water: 'rgb(221, 225, 229)',
    waterEdge: 'rgb(200, 207, 213)',
    waterInk: 'rgb(106, 114, 122)',
    depth1000: 'rgb(216, 221, 225)',
    depth3000: 'rgb(211, 216, 221)',
    depth6000: 'rgb(205, 211, 217)',
    isobath: 'rgba(160, 170, 180, 0.3)',
    isobathIndex: 'rgba(160, 170, 180, 0.5)',
    ice: 'rgb(240, 242, 244)',

    green: 'rgb(237, 240, 236)',
    greenDeep: 'rgb(231, 235, 230)',
    greenEdge: 'rgb(216, 222, 215)',
    greenInk: 'rgb(108, 115, 107)',

    // The network in white, ranked by the casing more than by the fill: a road is read by its
    // width first, and the casing darkens only as far as it takes to hold a white line on a white
    // ground.
    road: 'rgb(255, 255, 255)',
    roadCasing: 'rgb(226, 226, 226)',
    roadCasingMinor: 'rgb(232, 232, 232)',
    roadTunnel: 'rgb(250, 250, 250)',
    roadTunnelCasing: 'rgb(236, 236, 236)',
    tertiary: 'rgb(255, 255, 255)',
    tertiaryCasing: 'rgb(220, 220, 220)',
    tertiaryTunnel: 'rgb(250, 250, 250)',
    secondary: 'rgb(255, 255, 255)',
    secondaryCasing: 'rgb(214, 214, 214)',
    secondaryTunnel: 'rgb(248, 248, 248)',
    primary: 'rgb(253, 253, 253)',
    primaryCasing: 'rgb(208, 208, 208)',
    primaryTunnel: 'rgb(246, 246, 246)',
    trunk: 'rgb(250, 250, 250)',
    trunkCasing: 'rgb(202, 202, 202)',
    trunkTunnel: 'rgb(244, 244, 244)',
    motorway: 'rgb(246, 246, 246)',
    motorwayCasing: 'rgb(196, 196, 196)',
    motorwayTunnel: 'rgb(242, 242, 242)',
    bridgeCasing: 'rgb(210, 210, 210)',
    path: 'rgb(214, 214, 212)',
    rail: 'rgb(206, 206, 206)',
    railUrban: 'rgb(214, 214, 214)',
    railMinor: 'rgb(224, 224, 224)',
    railTunnel: 'rgb(232, 232, 232)',

    line: 'rgb(216, 216, 215)',
    lineFaint: 'rgb(228, 228, 227)',
    boundary: 'rgb(196, 196, 198)',

    // The names are the one strong value on the map, and they descend by weight, not hue. The
    // palest is held to 4.5:1 against the halo.
    ink: 'rgb(70, 70, 72)',
    inkTown: 'rgb(84, 84, 86)',
    inkVillage: 'rgb(96, 96, 98)',
    inkMuted: 'rgb(106, 106, 108)',
    inkFaint: 'rgb(116, 116, 118)',
    halo: 'rgba(255, 255, 255, 0.9)',
    icon: 'rgb(150, 150, 152)',

    contour: 'rgba(170, 170, 170, 0.22)',
    contourIndex: 'rgba(160, 160, 160, 0.36)',
    contourInk: 'rgb(116, 116, 118)',
    // The relief, half as strong as `openstreetmap`'s: enough to see the Alps, not enough for a slope
    // to read as a value in a choropleth drawn over it.
    lit1: 'rgba(255, 255, 255, 0.10)',
    lit2: 'rgba(255, 255, 255, 0.04)',
    shade1: 'rgba(70, 72, 76, 0.025)',
    shade2: 'rgba(70, 72, 76, 0.035)',
    shade3: 'rgba(70, 72, 76, 0.045)',
    shade4: 'rgba(70, 72, 76, 0.055)',
});
