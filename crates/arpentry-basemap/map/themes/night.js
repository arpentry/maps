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
 * `day` after dark: the same map, choosing to colour the same few things -- the water, the green
 * country, the points of interest -- on a blue-leaning charcoal ground, with the roads lit against
 * it and the names in a pale ink over dark halos.
 *
 * It is not `day` inverted. Inverting keeps each difference and reverses its sign, and a map at
 * night needs some of the signs it has by day. A street is lighter than the ground on both, or the
 * network reads as cracks in it; water and woods are under the ground on both, or a lake reads as
 * a clearing. And the road ranking turns over: by day the motorway is the darkest line on a pale
 * ground, at night the brightest on a dark one, because what ranks a road is how far it stands
 * from the ground, not which way. Which side of the ground each thing goes on is a decision about
 * what it is, so this states it, role for role with `day`.
 *
 * Like `day` it states every colour `openstreetmap` states, so a key added there later arrives here
 * in its daylight colour, which on this ground is impossible to miss.
 */
import openstreetmap from './openstreetmap.js';

// The ground, a blue-leaning charcoal rather than a black: a black ground leaves nothing darker to
// draw the water in, and a screen shows the steps near black worst of all.
const land = 'rgb(29, 33, 40)';
const landDim = 'rgb(34, 37, 44)';
const landInstitution = 'rgb(33, 36, 43)';
// A building stands over the ground, so it is a step lighter and its edge a step lighter again. It
// stays a clear step under the street, which in an old town is the only thing between two blocks.
const building = 'rgb(41, 45, 52)';
const buildingOutline = 'rgb(56, 61, 69)';
// What a building is used for, as a lean and not a shade, for the reason `day` gives.
const buildingCommercial = 'rgb(47, 44, 45)';
const buildingIndustrial = 'rgb(37, 44, 54)';
const buildingAgricultural = 'rgb(45, 44, 35)';
const paved = 'rgb(40, 43, 49)';
const pavedEdge = 'rgb(52, 55, 61)';

// Water is the ground's own lightness in a deep blue, told from it by hue: a lake darker still
// would be a hole in the screen, and a lighter one would glow.
const water = 'rgb(16, 34, 58)';
const waterEdge = 'rgb(36, 74, 118)';
const waterInk = 'rgb(122, 176, 226)';

// The greens are a shade under the ground and told apart by depth, as by day.
const greenField = 'rgb(33, 40, 35)';
const green = 'rgb(29, 48, 37)';
const greenDeep = 'rgb(24, 45, 32)';
const greenEdge = 'rgb(44, 80, 55)';
const greenInk = 'rgb(124, 186, 130)';

const sand = 'rgb(46, 43, 34)';
const rock = 'rgb(39, 41, 46)';
const ice = 'rgb(35, 49, 64)';
const earth = 'rgb(120, 102, 74)';

// The road hierarchy, one ramp of cool greys that brightens with the rank: a street a step over
// the ground, the motorway the brightest line on the map. The casing sits between the fill and the
// ground, which is what gives a street its edge where `day` draws a darker one.
const road = 'rgb(56, 61, 69)';
const roadCasing = 'rgb(43, 47, 54)';
const roadCasingMinor = 'rgb(39, 43, 50)';
const roadTunnel = 'rgb(42, 46, 53)';
const roadTunnelCasing = 'rgb(35, 39, 46)';
const tertiary = 'rgb(68, 73, 81)';
const tertiaryCasing = 'rgb(47, 51, 58)';
const tertiaryTunnel = 'rgb(48, 52, 59)';
const secondary = 'rgb(82, 87, 95)';
const secondaryCasing = 'rgb(51, 55, 62)';
const secondaryTunnel = 'rgb(54, 58, 65)';
const primary = 'rgb(98, 103, 111)';
const primaryCasing = 'rgb(55, 59, 66)';
const primaryTunnel = 'rgb(60, 64, 71)';
const trunk = 'rgb(116, 121, 129)';
const trunkCasing = 'rgb(59, 63, 70)';
const trunkTunnel = 'rgb(66, 70, 77)';
const motorway = 'rgb(136, 141, 149)';
const motorwayCasing = 'rgb(64, 68, 75)';
const motorwayTunnel = 'rgb(72, 76, 83)';
// The main roads below zoom 6 take the warm hue `day` gives them there, dimmed for the dark, for
// the reason `day` gives: a grey hairline there is read as a border.
const motorwayOverview = 'rgb(196, 140, 72)';
const trunkOverview = 'rgb(164, 122, 74)';
const bridgeCasing = 'rgb(24, 27, 33)';
const rail = 'rgb(96, 101, 108)';

// The inks, pale and descending by weight, each held to 4.5:1 against the halo. They stop short of
// white for the reason `day` stops its inks short of black.
const ink = 'rgb(232, 234, 238)';
const inkMuted = 'rgb(190, 193, 198)';
const inkFaint = 'rgb(162, 165, 170)';
const halo = 'rgba(20, 23, 28, 0.85)';

// The icons keep their categories' hues, lifted so that each stands off the ground as far as it
// does by day.
const iconOrange = 'rgb(248, 154, 58)';
const iconBlue = 'rgb(88, 164, 246)';
const iconGreen = 'rgb(76, 194, 150)';
const iconRed = 'rgb(248, 100, 100)';
const iconViolet = 'rgb(172, 136, 244)';
const iconMagenta = 'rgb(234, 114, 198)';
const iconNeutral = 'rgb(150, 154, 160)';

// The relief. The light falls from the same side as by day, lit slopes lighter and shaded ones
// darker, but far less of it: the daylight's lit slopes add a seventh of white, which on this
// ground outshone every road in the Alps. The shade carries the relief instead.
const lit1 = 'rgba(255, 255, 255, 0.04)';
const lit2 = 'rgba(255, 255, 255, 0.02)';
const shade1 = 'rgba(6, 8, 12, 0.10)';
const shade2 = 'rgba(6, 8, 12, 0.13)';
const shade3 = 'rgba(6, 8, 12, 0.16)';
const shade4 = 'rgba(6, 8, 12, 0.19)';

export default {
    ...openstreetmap,

    accommodationIconColor: iconViolet,
    aerialwayLineColor: 'rgb(100, 104, 110)',
    aerowayPolygonColor: 'rgb(37, 40, 46)',
    aerowayRunwayLineColor: secondary,
    aerowayTaxiwayLineColor: tertiary,
    amenityCollegeBackgroundFillColor: landInstitution,
    amenityFountainFillColor: water,
    amenityFountainFillOutlineColor: waterEdge,
    amenityGraveYardBackgroundFillColor: green,
    amenityHospitalBackgroundFillColor: 'rgb(38, 36, 43)',
    amenityIconColor: iconNeutral,
    amenityKinderGartenFillColor: landInstitution,
    amenityParkingOverlayFillColor: paved,
    amenityParkingOverlayOutlineColor: pavedEdge,
    amenityPublicBathIconColor: iconBlue,
    amenitySchoolFillColor: landInstitution,
    amenityUniversityBackgroundFillColor: landInstitution,
    attractionWaterSlideLineColor: waterEdge,
    backgroundColor: land,
    barrierCityWallLineColor: 'rgb(72, 76, 83)',
    barrierFenceLineColor: 'rgb(54, 58, 65)',
    barrierGuardRailBackgroundLineColor: 'rgb(60, 64, 71)',
    barrierHedgeLineColor: greenEdge,
    barrierWallLineColor: 'rgb(66, 70, 77)',
    bathymetryDepth1000FillColor: 'rgb(14, 30, 53)',
    bathymetryDepth3000FillColor: 'rgb(12, 26, 47)',
    bathymetryDepth6000FillColor: 'rgb(10, 22, 41)',
    // The bands darken into the night, which is the sea receding, as it should. The isobaths are
    // a few steps over them and no more: lit lines on a dark sea were the brightest marks on it.
    bathymetryIsobathIndexLineColor: 'rgba(23, 56, 92, 0.6)',
    bathymetryIsobathLineColor: 'rgba(21, 50, 83, 0.5)',
    bathymetryIsobathTextColor: waterInk,
    bathymetryIsobathTextHaloColor: 'rgba(10, 24, 44, 0.85)',
    boundaryAdminLevelLineColor: 'rgb(118, 104, 136)',
    buildingAgriculturalFillColor: buildingAgricultural,
    buildingCemeteryTextColor: greenInk,
    buildingCommercialFillColor: buildingCommercial,
    buildingFillColor: building,
    buildingIndustrialFillColor: buildingIndustrial,
    buildingNumberTextColor: inkFaint,
    buildingNumberTextHaloColor: halo,
    buildingOutlineColor: buildingOutline,
    defaultIconColor: iconNeutral,
    gastronomyIconColor: iconOrange,
    healthIconColor: iconRed,
    highwayBuswayLineColor: road,
    highwayBuswayOutlineColor: roadCasing,
    highwayDefaultConstructionLineColor: 'rgb(66, 70, 77)',
    highwayPathLineColor: earth,
    highwayLabelColor: inkMuted,
    highwayLabelHaloColor: halo,
    highwayLineUnclassifiedBridgeLineColor: road,
    highwayLivingStreetBridgeLineColor: road,
    highwayLivingStreetBridgeOutlineColor: bridgeCasing,
    highwayLivingStreetLineColor: road,
    highwayLivingStreetOutlineColor: roadCasingMinor,
    highwayLivingStreetTunnelLineColor: roadTunnel,
    highwayLivingStreetTunnelOutlineColor: roadTunnelCasing,
    highwayMotorwayBridgeLineColor: motorway,
    highwayMotorwayBridgeOutlineColor: bridgeCasing,
    highwayMotorwayLineColor: motorway,
    highwayMotorwayOutlineColor: motorwayCasing,
    highwayMotorwayOverviewLineColor: motorwayOverview,
    highwayMotorwayTunnelLineColor: motorwayTunnel,
    highwayMotorwayTunnelOutlineColor: roadTunnelCasing,
    highwayOnewayIconColor: inkFaint,
    highwayOnewayIconHaloColor: halo,
    highwayOutlinePedestrianBridgeLineColor: bridgeCasing,
    highwayPedestrianBridgeLineColor: 'rgb(52, 56, 63)',
    highwayPedestrianLineColor: 'rgb(48, 52, 59)',
    highwayPedestrianOutlineColor: roadCasingMinor,
    highwayPedestrianTunnelLineColor: roadTunnel,
    highwayPedestrianTunnelOutlineColor: roadTunnelCasing,
    highwayPrimaryBridgeLineColor: primary,
    highwayPrimaryBridgeOutlineColor: bridgeCasing,
    highwayPrimaryLineColor: primary,
    highwayPrimaryOutlineColor: primaryCasing,
    highwayPrimaryTunnelLineColor: primaryTunnel,
    highwayPrimaryTunnelOutlineColor: roadTunnelCasing,
    highwayRacewayBridgeLineColor: 'rgb(100, 72, 78)',
    highwayRacewayLineColor: 'rgb(86, 64, 70)',
    highwayRacewayTunnelLineColor: 'rgb(64, 52, 58)',
    highwayResidentialBridgeLineColor: road,
    highwayResidentialBridgeOutlineColor: bridgeCasing,
    highwayResidentialLineColor: road,
    highwayResidentialOutlineColor: roadCasingMinor,
    highwayResidentialTunnelLineColor: roadTunnel,
    highwayResidentialTunnelOutlineColor: roadTunnelCasing,
    highwaySecondaryBridgeLineColor: secondary,
    highwaySecondaryBridgeOutlineColor: bridgeCasing,
    highwaySecondaryLineColor: secondary,
    highwaySecondaryOutlineColor: secondaryCasing,
    highwaySecondaryTunnelLineColor: secondaryTunnel,
    highwaySecondaryTunnelOutlineColor: roadTunnelCasing,
    highwayServiceBridgeLineColor: road,
    highwayServiceBridgeOutlineColor: bridgeCasing,
    highwayServiceLineColor: 'rgb(50, 55, 62)',
    highwayServiceOutlineColor: roadCasingMinor,
    highwayServiceTunnelLineColor: roadTunnel,
    highwayServiceTunnelOutlineColor: roadTunnelCasing,
    highwayTertiaryBridgeLineColor: tertiary,
    highwayTertiaryBridgeOutlineColor: bridgeCasing,
    highwayTertiaryLineColor: tertiary,
    highwayTertiaryOutlineColor: tertiaryCasing,
    highwayTertiaryTunnelLineColor: tertiaryTunnel,
    highwayTertiaryTunnelOutlineColor: roadTunnelCasing,
    highwayTrackBridgeLineColor: 'rgb(132, 112, 80)',
    highwayTrackLineColor: 'rgb(104, 88, 64)',
    highwayTrackTunnelLineColor: 'rgb(70, 62, 52)',
    highwayTrunkBridgeLineColor: trunk,
    highwayTrunkBridgeOutlineColor: bridgeCasing,
    highwayTrunkLineColor: trunk,
    highwayTrunkOutlineColor: trunkCasing,
    highwayTrunkOverviewLineColor: trunkOverview,
    highwayTrunkTunnelLineColor: trunkTunnel,
    highwayTrunkTunnelOutlineColor: roadTunnelCasing,
    highwayUnclassifiedBridgeOutlineColor: bridgeCasing,
    highwayUnclassifiedLineColor: road,
    highwayUnclassifiedOutlineColor: roadCasingMinor,
    highwayUnclassifiedTunnelLineColor: roadTunnel,
    highwayUnclassifiedTunnelOutlineColor: roadTunnelCasing,
    historyIconColor: iconNeutral,
    landuseAllotmentsBackgroundFillColor: green,
    landuseBasinBackgroundFillColor: water,
    landuseBrowmfieldBackgroundFillColor: 'rgb(36, 38, 42)',
    landuseCemeteryBackgroundFillColor: green,
    landuseCommercialBackgroundFillColor: 'rgb(33, 35, 42)',
    landuseConstructionBackgroundFillColor: 'rgb(36, 38, 43)',
    landuseFarmlandBackgroundFillColor: greenField,
    landuseFarmyardBackgroundFillColor: 'rgb(37, 38, 38)',
    landuseForestOverlayFillColor: greenDeep,
    landuseForestTextColor: greenInk,
    landuseGaragesBackgroundFillColor: landDim,
    landuseGrassOverlayFillColor: green,
    landuseGreenfieldBackgroundFillColor: greenField,
    landuseGreenhouseHorticultureOverlayFillColor: greenField,
    landuseIndustrialBackgroundFillColor: landDim,
    landuseIndustrialTextColor: inkFaint,
    landuseLandfillBackgroundFillColor: 'rgb(36, 38, 42)',
    landuseMeadowOverlayFillColor: green,
    landuseMilitaryOverlayFillColor: 'rgba(160, 80, 72, 0.07)',
    landuseOrchardOverlayFillColor: greenDeep,
    landusePedestrianBackgroundFillColor: 'rgb(36, 39, 46)',
    landusePlantNurseryBackgroundFillColor: greenDeep,
    landuseQuarryBackgroundFillColor: 'rgb(40, 41, 44)',
    landuseQuarryTextColor: inkFaint,
    landuseRailwayBackgroundFillColor: landDim,
    landuseRecreationGroundBackgroundFillColor: green,
    landuseReligiousBackgroundFillColor: 'rgb(35, 37, 44)',
    landuseResidentialBackgroundFillColor: land,
    landuseRetailBackgroundFillColor: 'rgb(35, 35, 42)',
    landuseSaltPondBackgroundFillColor: water,
    landuseVillageGreenBackgroundFillColor: green,
    landuseVineyardBackgroundFillColor: greenDeep,
    leisureDogParkOverlayFillColor: green,
    leisureFitnessStationOverlayFillColor: green,
    leisureFitnessStationOverlayOutlineColor: greenEdge,
    leisureGardenBackgroundFillColor: green,
    leisureGolfCourseBackgroundFillColor: green,
    leisureIceRinkOverlayFillColor: ice,
    leisureIceRinkOverlayOutlineColor: 'rgb(56, 76, 96)',
    leisureIconColor: iconGreen,
    leisureMarinaOverlayFillColor: 'rgb(22, 42, 66)',
    leisureMarinaOverlayOutlineColor: waterEdge,
    leisureMiniatureGolfOverlayFillColor: greenDeep,
    leisureNatureReserveLineColor: 'rgba(80, 140, 92, 0.55)',
    leisureParkBackgroundFillColor: green,
    leisureParkTextColor: greenInk,
    leisurePitchOverlayFillColor: 'rgb(30, 58, 40)',
    leisurePitchOverlayOutlineColor: greenEdge,
    leisurePitchTextColor: greenInk,
    leisurePlayGroundOverlayFillColor: green,
    leisurePlayGroundOverlayOutlineColor: greenEdge,
    leisureSportsCentreBackgroundFillColor: green,
    leisureStadiumOverlayFillColor: green,
    leisureStadiumTextColor: greenInk,
    leisureSwimmingPoolBackgroundFillColor: water,
    leisureSwimmingPoolOverlayOutlineColor: waterEdge,
    leisureTrackBackgroundFillColor: green,
    leisureTrackBackgroundFillOutlineColor: greenEdge,
    leisureTrackLineColor: green,
    manMadeBridgeFillColor: 'rgb(46, 50, 57)',
    manMadeGroyneFillColor: 'rgb(44, 48, 55)',
    manMadeIconColor: iconNeutral,
    manMadePierFillColor: 'rgb(46, 50, 57)',
    manMadePierLineColor: land,
    manMadePierTextColor: inkMuted,
    manMadePierTextHaloColor: halo,
    manMadeWasteWaterPlantFillColor: landDim,
    naturalBareRockBackgroundFillColor: rock,
    naturalBeachGravelOverlayFillColor: 'rgb(44, 42, 36)',
    naturalBeachOverlayFillColor: sand,
    naturalCliffLineColor: 'rgb(74, 77, 82)',
    naturalGlacierBackgroundFillColor: ice,
    naturalGlacierTextColor: waterInk,
    naturalGrasslandBackgroundFillColor: green,
    naturalHeathBackgroundFillColor: 'rgb(36, 44, 31)',
    naturalPeakIconColor: 'rgb(156, 144, 128)',
    naturalPeakTextColor: 'rgb(184, 172, 156)',
    naturalSandOverlayFillColor: sand,
    naturalScreeBackgroundFillColor: rock,
    naturalScrubOverlayFillColor: 'rgb(28, 48, 35)',
    naturalShingleBackgroundFillColor: rock,
    naturalTreeCircleColor: 'rgb(42, 78, 53)',
    naturalTreeRowLineColor: greenEdge,
    naturalTrunkCircleColor: earth,
    naturalWaterFillColor: water,
    naturalWetlandOverlayFillColor: 'rgb(22, 44, 47)',
    naturalWoodBackgroundFillColor: greenDeep,
    oceanWaterFillColor: water,
    officeIconColor: 'rgb(128, 156, 214)',
    pedestrianAreaFillColor: 'rgb(38, 41, 48)',
    placeCityTextColor: ink,
    placeCountryTextColor: 'rgb(208, 211, 217)',
    placeCountryTextHaloColor: halo,
    placeLocalityTextColor: inkFaint,
    placeRegionTextColor: 'rgb(176, 179, 185)',
    placeSuburbTextColor: inkFaint,
    placeTextHaloColor: halo,
    placeTownTextColor: 'rgb(222, 224, 229)',
    placeVillageTextColor: 'rgb(204, 207, 212)',
    pointIconHaloColor: halo,
    pointTextColor: 'rgb(214, 217, 222)',
    pointTextHaloColor: halo,
    powerCableLineColor: 'rgb(62, 66, 73)',
    powerIconColor: iconNeutral,
    powerPlantBackgroundFillColor: landDim,
    powerPlantBackgroundOutlineColor: 'rgb(48, 51, 57)',
    powerTowerCircleColor: 'rgb(84, 88, 95)',
    railwayLineColor: rail,
    railwayMinorLineColor: 'rgb(60, 64, 71)',
    railwayTunnelColor: 'rgb(52, 56, 63)',
    railwayUrbanLineColor: 'rgb(78, 82, 89)',
    religionIconColor: iconNeutral,
    routeFerryLineColor: 'rgb(56, 104, 156)',
    selectionColor: 'rgb(239, 68, 68)',
    selectionInkColor: 'rgb(255, 255, 255)',
    shopIconColor: iconMagenta,
    terrainContourIndexLineColor: 'rgba(140, 120, 88, 0.5)',
    terrainContourLineColor: 'rgba(120, 104, 78, 0.4)',
    terrainContourTextColor: 'rgb(176, 156, 122)',
    terrainContourTextHaloColor: halo,
    terrainHillshadeLit1FillColor: lit1,
    terrainHillshadeLit2FillColor: lit2,
    terrainHillshadeShade1FillColor: shade1,
    terrainHillshadeShade2FillColor: shade2,
    terrainHillshadeShade3FillColor: shade3,
    terrainHillshadeShade4FillColor: shade4,
    tourismAttractionFillColor: 'rgb(38, 39, 44)',
    tourismCampSiteFillColor: green,
    transportDefaultIconColor: iconViolet,
    transportationIconColor: iconBlue,
    waterIconColor: waterInk,
    waterwayLineColor: waterEdge,
    waterwayTextColor: waterInk,
    waterwayTextHaloColor: halo,
    waterwayTunnelColor: 'rgb(28, 50, 78)',
};
