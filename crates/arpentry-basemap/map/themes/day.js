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
 * A quiet basemap in the manner of the mobile maps of the last decade, Apple Maps above all: warm
 * off-white ground, soft blue water, muted greens, white roads over light casings, and labels doing
 * most of the work of telling one thing from another.
 *
 * Most other themes in this directory are `openstreetmap` put through a transform of each colour,
 * which is what those themes are: a map drained of colour, or seen through a colour vision
 * deficiency. This one is a palette, and `night` is the same palette after dark. No transform
 * reaches it, because the difference is not in the colours but in what the map chooses to colour
 * at all. OpenStreetMap Carto, which `openstreetmap` follows, gives every land use a hue of its
 * own, and a motorway is pink because pink is the colour that class of road has been drawn in for
 * a century of paper maps. A map made for a screen you hold in one hand keeps hue for the few
 * things a reader looks for and flattens everything else towards the ground, so that a label or a
 * route laid over it stays the loudest thing on the screen.
 *
 * It states every colour `openstreetmap` states, so that the two differ only where they mean to and
 * a value never arrives here by accident. The spread underneath is the fallback for a key added to
 * `openstreetmap` later: it will appear here in that theme's colour until this file names it.
 */
import openstreetmap from './openstreetmap.js';

// Quiet is not drained. The palette keeps its saturation and spends it on three things, the water,
// the open country and the pins, and takes it away from everything else.

// The ground, and the surfaces that sit directly on it, all within a few steps of each other so
// that nothing on the ground competes with what is drawn over it. This is what a built-up area
// comes out as, the buildings and roads of a town reading against it rather than colouring it.
const land = 'rgb(244, 241, 233)';
const landDim = 'rgb(239, 237, 230)';
const landInstitution = 'rgb(242, 239, 230)';
// A building is neutral where the ground it stands on is warm, which is what separates the two:
// they are within a few steps of each other in lightness, and a building drawn warm at that
// distance sinks into the ground rather than sitting on it. What draws the shape is the edge,
// which is darker than either by a wide margin.
const building = 'rgb(230, 229, 227)';
const buildingOutline = 'rgb(188, 186, 184)';
// A building on land that is worked, traded on or farmed, one step off the neutral above and
// no further. These are read in quantity and against each other, so what tells them apart is
// which way each leans, warm for trade, cool for industry, earth for farming, and not how dark
// it is: a building that darkens with its zoning reads as a taller building.
const buildingCommercial = 'rgb(234, 226, 216)';
const buildingIndustrial = 'rgb(224, 227, 230)';
const buildingAgricultural = 'rgb(232, 226, 211)';
// Paved ground, a car park above all. The one surface on the ground that is not within a few steps
// of it: a car park drawn in the ground's warm off-white disappears into the campus or the estate it
// serves, and a reader looking for where to leave the car finds only the P. It is a cool grey, the
// colour of the tarmac, and as far from the ground as `openstreetmap` sets it from its own. It
// sits within a step of the building fill, and it is the building's outline that tells them apart.
const paved = 'rgb(226, 226, 223)';
const pavedEdge = 'rgb(212, 212, 208)';

// Water is the most saturated thing on the map, being the thing a reader finds first.
const water = 'rgb(156, 212, 240)';
const waterEdge = 'rgb(120, 191, 227)';
const waterInk = 'rgb(51, 120, 165)';

// Four greens, yellow rather than blue, and told apart by depth: open country is the palest and
// the most of what a reader sees outside a town, tended ground sits above it, and tree cover is
// the deepest. Between them they are what makes the countryside read as countryside.
const greenField = 'rgb(223, 232, 186)';
const green = 'rgb(200, 226, 170)';
const greenDeep = 'rgb(187, 217, 161)';
const greenEdge = 'rgb(172, 204, 146)';
const greenInk = 'rgb(87, 123, 76)';

const sand = 'rgb(241, 234, 215)';
const rock = 'rgb(230, 228, 220)';
const ice = 'rgb(226, 238, 244)';
const earth = 'rgb(198, 184, 152)';

// The road hierarchy, which is a single ramp of neutral greys from white up to the motorway. No
// class carries a hue: what ranks a road is how dark it is, the motorway being the darkest thing
// drawn on the ground and an ordinary street the lightest. A paper map ranks roads by colour
// because colour is what it has; a screen map has a reader holding it at arm's length, and a ramp
// of one hue is read at a glance where a set of hues has to be learnt. The classes step down from
// the street by the same amount each, fourteen in two hundred and fifty five, so that no two are
// harder to tell apart than any other two. A casing is twenty under its road, and a tunnel halfway
// back to the street.
const road = 'rgb(248, 249, 249)';
const roadCasing = 'rgb(222, 224, 227)';
const roadCasingMinor = 'rgb(232, 234, 236)';
const roadTunnel = 'rgb(250, 250, 250)';
const roadTunnelCasing = 'rgb(236, 238, 240)';
const tertiary = 'rgb(230, 232, 236)';
const tertiaryCasing = 'rgb(210, 212, 216)';
const tertiaryTunnel = 'rgb(239, 240, 242)';
const secondary = 'rgb(216, 218, 222)';
const secondaryCasing = 'rgb(196, 198, 202)';
const secondaryTunnel = 'rgb(232, 233, 235)';
const primary = 'rgb(202, 204, 208)';
const primaryCasing = 'rgb(182, 184, 188)';
const primaryTunnel = 'rgb(225, 226, 228)';
const trunk = 'rgb(188, 190, 194)';
const trunkCasing = 'rgb(168, 170, 174)';
const trunkTunnel = 'rgb(218, 219, 221)';
const motorway = 'rgb(174, 176, 180)';
const motorwayCasing = 'rgb(154, 156, 160)';
const motorwayTunnel = 'rgb(211, 212, 214)';
// The one exception, the main roads below zoom 6 (`highway_overview`). There a road is a hair
// across a country and so is a border, and a ramp of greys made one web of the two. They take the
// warm hue nothing else at that scale is drawn in: the ground is an off-white, the borders a violet
// grey, the water blue and the country green.
const motorwayOverview = 'rgb(214, 134, 52)';
const trunkOverview = 'rgb(226, 160, 84)';
const rail = 'rgb(186, 188, 192)';

// Labels carry the map, so they are neutral and they descend by weight, not by hue. They are a
// grey and not a black: a label darker than this stops reading as part of the map and starts
// reading as something laid on top of it.
//
// The palest of the three is where the descent stops. A label is small text by any measure that
// sets one, so it is held to 4.5:1 against the halo it is read against, and this grey clears that
// with room to spare where the one it replaces did not. What the ramp cannot say in lightness a
// label says in size, in weight, and in the letters of a district set apart.
const ink = 'rgb(66, 68, 68)';
const inkMuted = 'rgb(91, 93, 93)';
const inkFaint = 'rgb(104, 106, 106)';
const halo = 'rgba(255, 255, 255, 0.9)';

// Points of interest are where the rest of the saturation goes: a handful of strong hues, each
// standing for a category a reader is looking for by name.
const iconOrange = 'rgb(236, 138, 48)';
const iconBlue = 'rgb(52, 132, 212)';
const iconGreen = 'rgb(64, 150, 120)';
const iconRed = 'rgb(224, 72, 76)';
const iconViolet = 'rgb(144, 104, 204)';
const iconMagenta = 'rgb(198, 88, 168)';
const iconNeutral = 'rgb(126, 124, 118)';

export default {
    ...openstreetmap,

    accommodationIconColor: iconViolet,
    aerialwayLineColor: 'rgb(168, 170, 174)',
    aerowayPolygonColor: 'rgb(236, 235, 231)',
    aerowayRunwayLineColor: 'rgb(222, 224, 227)',
    aerowayTaxiwayLineColor: 'rgb(230, 232, 234)',
    amenityCollegeBackgroundFillColor: landInstitution,
    amenityFountainFillColor: water,
    amenityFountainFillOutlineColor: waterEdge,
    amenityGraveYardBackgroundFillColor: 'rgb(210, 226, 176)',
    amenityHospitalBackgroundFillColor: 'rgb(243, 237, 231)',
    amenityIconColor: iconNeutral,
    amenityKinderGartenFillColor: landInstitution,
    amenityParkingOverlayFillColor: paved,
    amenityParkingOverlayOutlineColor: pavedEdge,
    amenityPublicBathIconColor: iconBlue,
    amenitySchoolFillColor: landInstitution,
    amenityUniversityBackgroundFillColor: landInstitution,
    attractionWaterSlideLineColor: waterEdge,
    backgroundColor: land,
    barrierCityWallLineColor: 'rgb(202, 204, 208)',
    barrierFenceLineColor: 'rgb(214, 216, 219)',
    barrierGuardRailBackgroundLineColor: 'rgb(210, 212, 216)',
    barrierHedgeLineColor: greenDeep,
    barrierWallLineColor: 'rgb(206, 208, 212)',
    // The sea floor as `openstreetmap` draws it, from this theme's water: a third of the way in
    // lightness, and half in chroma, from the water to the ramp it used to have, which made the
    // abyss the darkest large area on the map and the sea its subject. The isobaths a few steps
    // under the deepest band, so that they stay lines without leading.
    bathymetryDepth1000FillColor: 'rgb(148, 208, 238)',
    bathymetryDepth3000FillColor: 'rgb(137, 201, 234)',
    bathymetryDepth6000FillColor: 'rgb(129, 194, 230)',
    bathymetryIsobathIndexLineColor: 'rgba(105, 174, 212, 0.6)',
    bathymetryIsobathLineColor: 'rgba(119, 185, 219, 0.45)',
    bathymetryIsobathTextColor: waterInk,
    bathymetryIsobathTextHaloColor: 'rgba(226, 244, 252, 0.9)',
    boundaryAdminLevelLineColor: 'rgb(192, 186, 196)',
    buildingAgriculturalFillColor: buildingAgricultural,
    buildingCemeteryTextColor: greenInk,
    buildingCommercialFillColor: buildingCommercial,
    buildingFillColor: building,
    buildingIndustrialFillColor: buildingIndustrial,
    buildingNumberTextColor: 'rgb(116, 114, 108)',
    buildingNumberTextHaloColor: halo,
    buildingOutlineColor: buildingOutline,
    defaultIconColor: iconNeutral,
    gastronomyIconColor: iconOrange,
    healthIconColor: iconRed,
    highwayBuswayLineColor: road,
    highwayBuswayOutlineColor: roadCasing,
    highwayDefaultConstructionLineColor: 'rgb(212, 214, 218)',
    highwayPathLineColor: earth,
    highwayLabelColor: inkMuted,
    highwayLabelHaloColor: halo,
    highwayLineUnclassifiedBridgeLineColor: road,
    highwayLivingStreetBridgeLineColor: road,
    highwayLivingStreetBridgeOutlineColor: roadCasing,
    highwayLivingStreetLineColor: road,
    highwayLivingStreetOutlineColor: roadCasingMinor,
    highwayLivingStreetTunnelLineColor: roadTunnel,
    highwayLivingStreetTunnelOutlineColor: roadTunnelCasing,
    highwayMotorwayBridgeLineColor: motorway,
    highwayMotorwayBridgeOutlineColor: 'rgb(160, 162, 168)',
    highwayMotorwayLineColor: motorway,
    highwayMotorwayOutlineColor: motorwayCasing,
    highwayMotorwayOverviewLineColor: motorwayOverview,
    highwayMotorwayTunnelLineColor: motorwayTunnel,
    highwayMotorwayTunnelOutlineColor: 'rgb(198, 200, 205)',
    highwayOnewayIconColor: inkFaint,
    highwayOnewayIconHaloColor: halo,
    highwayOutlinePedestrianBridgeLineColor: 'rgb(210, 212, 216)',
    highwayPedestrianBridgeLineColor: 'rgb(240, 239, 234)',
    highwayPedestrianLineColor: 'rgb(242, 240, 234)',
    highwayPedestrianOutlineColor: 'rgb(226, 227, 230)',
    highwayPedestrianTunnelLineColor: 'rgb(246, 245, 241)',
    highwayPedestrianTunnelOutlineColor: 'rgb(233, 234, 237)',
    highwayPrimaryBridgeLineColor: primary,
    highwayPrimaryBridgeOutlineColor: 'rgb(172, 174, 180)',
    highwayPrimaryLineColor: primary,
    highwayPrimaryOutlineColor: primaryCasing,
    highwayPrimaryTunnelLineColor: primaryTunnel,
    highwayPrimaryTunnelOutlineColor: 'rgb(196, 198, 203)',
    highwayRacewayBridgeLineColor: 'rgb(238, 200, 204)',
    highwayRacewayLineColor: 'rgb(244, 216, 219)',
    highwayRacewayTunnelLineColor: 'rgb(248, 232, 234)',
    highwayResidentialBridgeLineColor: road,
    highwayResidentialBridgeOutlineColor: roadCasing,
    highwayResidentialLineColor: road,
    highwayResidentialOutlineColor: roadCasingMinor,
    highwayResidentialTunnelLineColor: roadTunnel,
    highwayResidentialTunnelOutlineColor: roadTunnelCasing,
    highwaySecondaryBridgeLineColor: secondary,
    highwaySecondaryBridgeOutlineColor: 'rgb(186, 188, 194)',
    highwaySecondaryLineColor: secondary,
    highwaySecondaryOutlineColor: secondaryCasing,
    highwaySecondaryTunnelLineColor: secondaryTunnel,
    highwaySecondaryTunnelOutlineColor: 'rgb(208, 210, 215)',
    highwayServiceBridgeLineColor: road,
    highwayServiceBridgeOutlineColor: roadCasingMinor,
    highwayServiceLineColor: road,
    highwayServiceOutlineColor: 'rgb(228, 230, 233)',
    highwayServiceTunnelLineColor: roadTunnel,
    highwayServiceTunnelOutlineColor: 'rgb(236, 238, 240)',
    highwayTertiaryBridgeLineColor: tertiary,
    highwayTertiaryBridgeOutlineColor: 'rgb(200, 202, 207)',
    highwayTertiaryLineColor: tertiary,
    highwayTertiaryOutlineColor: tertiaryCasing,
    highwayTertiaryTunnelLineColor: tertiaryTunnel,
    highwayTertiaryTunnelOutlineColor: 'rgb(218, 220, 224)',
    highwayTrackBridgeLineColor: 'rgb(186, 170, 138)',
    highwayTrackLineColor: 'rgb(214, 200, 170)',
    highwayTrackTunnelLineColor: 'rgb(226, 214, 190)',
    highwayTrunkBridgeLineColor: trunk,
    highwayTrunkBridgeOutlineColor: 'rgb(174, 177, 183)',
    highwayTrunkLineColor: trunk,
    highwayTrunkOutlineColor: trunkCasing,
    highwayTrunkOverviewLineColor: trunkOverview,
    highwayTrunkTunnelLineColor: trunkTunnel,
    highwayTrunkTunnelOutlineColor: 'rgb(206, 209, 214)',
    highwayUnclassifiedBridgeOutlineColor: roadCasing,
    highwayUnclassifiedLineColor: road,
    highwayUnclassifiedOutlineColor: roadCasingMinor,
    highwayUnclassifiedTunnelLineColor: roadTunnel,
    highwayUnclassifiedTunnelOutlineColor: roadTunnelCasing,
    historyIconColor: iconNeutral,
    landuseAllotmentsBackgroundFillColor: green,
    landuseBasinBackgroundFillColor: water,
    landuseBrowmfieldBackgroundFillColor: 'rgb(230, 228, 216)',
    landuseCemeteryBackgroundFillColor: 'rgb(210, 226, 176)',
    landuseCommercialBackgroundFillColor: 'rgb(242, 239, 229)',
    landuseConstructionBackgroundFillColor: 'rgb(235, 233, 223)',
    landuseFarmlandBackgroundFillColor: greenField,
    landuseFarmyardBackgroundFillColor: 'rgb(238, 231, 208)',
    landuseForestOverlayFillColor: greenDeep,
    landuseForestTextColor: greenInk,
    landuseGaragesBackgroundFillColor: landDim,
    landuseGrassOverlayFillColor: green,
    landuseGreenfieldBackgroundFillColor: greenField,
    landuseGreenhouseHorticultureOverlayFillColor: greenField,
    landuseIndustrialBackgroundFillColor: landDim,
    landuseIndustrialTextColor: 'rgb(116, 114, 109)',
    landuseLandfillBackgroundFillColor: 'rgb(230, 228, 216)',
    landuseMeadowOverlayFillColor: green,
    landuseMilitaryOverlayFillColor: 'rgba(226, 172, 166, 0.18)',
    landuseOrchardOverlayFillColor: greenDeep,
    landusePedestrianBackgroundFillColor: 'rgb(240, 238, 230)',
    landusePlantNurseryBackgroundFillColor: greenDeep,
    landuseQuarryBackgroundFillColor: 'rgb(228, 226, 216)',
    landuseQuarryTextColor: 'rgb(113, 111, 106)',
    landuseRailwayBackgroundFillColor: landDim,
    landuseRecreationGroundBackgroundFillColor: green,
    landuseReligiousBackgroundFillColor: 'rgb(237, 234, 224)',
    landuseResidentialBackgroundFillColor: 'rgb(242, 239, 230)',
    landuseRetailBackgroundFillColor: 'rgb(243, 238, 228)',
    landuseSaltPondBackgroundFillColor: water,
    landuseVillageGreenBackgroundFillColor: green,
    landuseVineyardBackgroundFillColor: greenDeep,
    leisureDogParkOverlayFillColor: green,
    leisureFitnessStationOverlayFillColor: green,
    leisureFitnessStationOverlayOutlineColor: greenEdge,
    leisureGardenBackgroundFillColor: green,
    leisureGolfCourseBackgroundFillColor: green,
    leisureIceRinkOverlayFillColor: ice,
    leisureIceRinkOverlayOutlineColor: 'rgb(198, 222, 232)',
    leisureIconColor: iconGreen,
    leisureMarinaOverlayFillColor: 'rgb(204, 230, 244)',
    leisureMarinaOverlayOutlineColor: waterEdge,
    leisureMiniatureGolfOverlayFillColor: greenDeep,
    leisureNatureReserveLineColor: 'rgba(150, 196, 128, 0.6)',
    leisureParkBackgroundFillColor: green,
    leisureParkTextColor: greenInk,
    leisurePitchOverlayFillColor: 'rgb(186, 220, 152)',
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
    manMadeBridgeFillColor: 'rgb(226, 228, 231)',
    manMadeGroyneFillColor: 'rgb(222, 224, 227)',
    manMadeIconColor: iconNeutral,
    manMadePierFillColor: 'rgb(226, 228, 231)',
    manMadePierLineColor: land,
    manMadePierTextColor: inkMuted,
    manMadePierTextHaloColor: halo,
    manMadeWasteWaterPlantFillColor: landDim,
    naturalBareRockBackgroundFillColor: rock,
    naturalBeachGravelOverlayFillColor: 'rgb(236, 228, 204)',
    naturalBeachOverlayFillColor: sand,
    naturalCliffLineColor: 'rgb(200, 198, 190)',
    naturalGlacierBackgroundFillColor: ice,
    naturalGlacierTextColor: 'rgb(89, 118, 134)',
    naturalGrasslandBackgroundFillColor: green,
    naturalHeathBackgroundFillColor: 'rgb(214, 224, 168)',
    naturalPeakIconColor: 'rgb(138, 126, 110)',
    naturalPeakTextColor: 'rgb(116, 104, 90)',
    naturalSandOverlayFillColor: sand,
    naturalScreeBackgroundFillColor: rock,
    naturalScrubOverlayFillColor: 'rgb(206, 228, 172)',
    naturalShingleBackgroundFillColor: rock,
    naturalTreeCircleColor: 'rgb(150, 200, 132)',
    naturalTreeRowLineColor: greenDeep,
    naturalTrunkCircleColor: earth,
    naturalWaterFillColor: water,
    naturalWetlandOverlayFillColor: 'rgb(196, 228, 206)',
    naturalWoodBackgroundFillColor: greenDeep,
    oceanWaterFillColor: water,
    officeIconColor: 'rgb(88, 120, 178)',
    pedestrianAreaFillColor: 'rgb(240, 238, 230)',
    placeCityTextColor: ink,
    placeCountryTextColor: 'rgb(84, 86, 86)',
    placeCountryTextHaloColor: halo,
    placeLocalityTextColor: inkFaint,
    placeRegionTextColor: 'rgb(102, 104, 104)',
    placeSuburbTextColor: 'rgb(104, 106, 106)',
    placeTextHaloColor: halo,
    placeTownTextColor: 'rgb(78, 80, 80)',
    placeVillageTextColor: 'rgb(96, 98, 98)',
    pointIconHaloColor: halo,
    pointTextColor: ink,
    pointTextHaloColor: halo,
    powerCableLineColor: 'rgb(212, 214, 218)',
    powerIconColor: iconNeutral,
    powerPlantBackgroundFillColor: landDim,
    powerPlantBackgroundOutlineColor: 'rgb(218, 217, 210)',
    powerTowerCircleColor: 'rgb(188, 190, 194)',
    railwayLineColor: rail,
    railwayMinorLineColor: 'rgb(210, 212, 216)',
    railwayTunnelColor: 'rgb(220, 222, 226)',
    railwayUrbanLineColor: 'rgb(200, 202, 206)',
    religionIconColor: iconNeutral,
    routeFerryLineColor: 'rgb(122, 178, 216)',
    // Deeper than `iconRed`, so that a chosen pharmacy is told from the pharmacies beside it by
    // more than the disc under it.
    selectionColor: 'rgb(220, 38, 38)',
    selectionInkColor: 'rgb(255, 255, 255)',
    shopIconColor: iconMagenta,
    terrainContourIndexLineColor: 'rgba(186, 172, 138, 0.6)',
    terrainContourLineColor: 'rgba(198, 186, 156, 0.45)',
    terrainContourTextColor: 'rgba(125, 113, 88, 1)',
    terrainContourTextHaloColor: 'rgba(255, 255, 255, 0.9)',
    tourismAttractionFillColor: 'rgb(238, 232, 216)',
    tourismCampSiteFillColor: green,
    transportDefaultIconColor: iconViolet,
    transportationIconColor: iconBlue,
    waterIconColor: waterInk,
    waterwayLineColor: water,
    waterwayTextColor: waterInk,
    waterwayTextHaloColor: halo,
    waterwayTunnelColor: 'rgb(200, 230, 246)',
};
