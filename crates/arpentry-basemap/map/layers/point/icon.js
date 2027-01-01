/**
 Licensed under the Apache License, Version 2.0
 (the 'License'); you may not use this file except in compliance with
 the License.  You may obtain a copy of the License at

 http://www.apache.org/licenses/LICENSE-2.0

 Unless required by applicable law or agreed to in writing, software
 distributed under the License is distributed on an 'AS IS' BASIS,
 WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 See the License for the specific language governing permissions and
 limitations under the License.
 **/
import {asLayerObject, withSymbolSortKeys} from '../../utils/utils.js';
import theme from '../../theme.js';
import {TRANSLATIONS} from '../../languages.js';

/**
 * The zoom each band arrives at.
 *
 * Two hundred and fifty six classes used to land on the map in one step at 16, and a city centre
 * came out as a field of icons: three tiles over the old town of Zurich offer eleven hundred and
 * eighty two of them, where a tile has room to draw perhaps thirty. Which thirty a reader saw was
 * settled by the collision grid rather than by anything anyone chose.
 *
 * So they arrive over three zooms, the way the road names do in `highway/label.js`, and for the
 * same reason: what a reader navigates by first, then what they are usually looking for, then the
 * rest. Five hundred and seventy seven of those eleven hundred are shops and places to eat, and
 * four hundred and eighty nine are street furniture -- benches, bins, bollards, gates, vending
 * machines -- of which thirty six carry a name. The rest is the hundred and sixteen a stranger
 * navigates by, which is about what a tile can hold.
 *
 * Each zoom quarters the ground a tile covers, so a band held back one zoom is drawn against four
 * times the room: the shops arrive at 17 as roughly a hundred and forty to a tile, and the street
 * furniture at 18 as thirty.
 *
 * A few classes arrive early despite this, and are meant to. What admits a feature to a zoom is a
 * lookup gathered per attribute, so a class sharing an attribute value with an earlier band comes
 * in with it: a street-side parking bay is admitted at 16 along with the car parks, because both
 * are `amenity=parking`. The chain then answers with the narrower directive, so it is drawn as the
 * quiet parking mark it should be rather than as a car park, and there are two of them in a tile
 * over the old town. Separating them would mean asking each class its own question, which is the
 * two hundred and fifty six comparisons the gathering exists to avoid.
 */
const ARRIVAL = {
    interchange: 16,
    emergency: 16,
    civic: 16,
    landmark: 16,
    transport: 16,
    commerce: 17,
    detail: 18,
};

/**
 * What a class of point is worth when two of them want the same piece of the screen.
 *
 * A reader looks at a city centre for the station, the hospital, the town hall and the church
 * before they look at it for the nearest of three hundred shops, and the ones they look for are
 * the ones there are fewest of. So the bands run from what a stranger navigates by down to what
 * is worth an icon only where there is room for one, and `withSymbolSortKey` turns a band and the
 * position within it into the key MapLibre reads.
 *
 * The bands are coarse on purpose. They rank a class against the classes of other subjects; those
 * of one subject are ranked by the order they are written in.
 */
const PRIORITY = {
    // Where a journey changes mode. Few, named, and the thing a route is built out of.
    interchange: 0,
    // What a reader looks for when something has gone wrong.
    emergency: 1,
    // The institutions a stranger asks for by name.
    civic: 2,
    // What a place is known for, and what it is recognised by from across a square.
    landmark: 3,
    // The rest of getting about: stops, ranks, car parks, fuel. Useful, and repetitive.
    transport: 4,
    // Shops, food and lodging. What most of the points are, and mostly interchangeable.
    commerce: 5,
    // Street furniture and equipment, down to the bins and the bollards.
    detail: 6,
};

/**
 * Gives each directive the zoom its band arrives at, which `asFilterProperty` gathers into a step.
 *
 * Read off the priority rather than written on each directive: the band already says what a class
 * is worth, and when it is drawn follows from that. A class that wants a zoom of its own says so
 * itself and keeps it.
 */
const BANDS = Object.fromEntries(Object.entries(PRIORITY).map(([band, value]) => [value, band]));

function arriving(directives) {
    return directives.map((directive) => directive['minzoom'] !== undefined ? directive : {
        ...directive,
        minzoom: ARRIVAL[BANDS[directive['priority']]],
    });
}

/**
 * The classes of point and the icon each is drawn with, by what a class is worth and what it is
 * the colour of.
 *
 * Every icon is asked for by the tags it stands for: `amenity=cafe`, either of two values as
 * `shop=photo|photography`, all of several tags with ` & `, any value of a tag by its key alone,
 * and a list where any of several such will do. Where two classes claim the same point, the one
 * that asks for more has it, wherever it is written. Inside a group the first are worth the most.
 *
 * Summits are not here, `point_summit` reaching lower than this layer does and carrying their
 * elevation, nor cities, whose dot `point_city` draws while a city is smaller than its name.
 */
const POINTS = [
    ['interchange', theme.transportationIconColor, {
        'place-6': 'railway=station|halt|tram_stop',
        'entrance': 'railway=subway_entrance',
        'bus_station': 'amenity=bus_station',
    }],
    ['interchange', theme.transportDefaultIconColor, {
        'aerodrome': 'aeroway=aerodrome',
        'ferry': 'amenity=ferry_terminal',
        'helipad': 'aeroway=helipad',
    }],

    ['emergency', theme.healthIconColor, {
        'hospital': 'amenity=hospital',
        'pharmacy': 'amenity=pharmacy',
        'doctors': 'amenity=doctors|clinic',
    }],
    ['emergency', theme.amenityIconColor, {
        'police': 'amenity=police',
        'firestation': 'amenity=fire_station',
        'emergency_phone': 'emergency=phone',
    }],

    ['civic', theme.amenityIconColor, {
        'town_hall': 'amenity=townhall',
        'office': 'tourism=information & information=office',
        'post_office': 'amenity=post_office',
        'library': 'amenity=library',
        'courthouse': 'amenity=courthouse',
        'community_centre': 'amenity=community_centre',
        'social_facility': 'amenity=social_facility',
        'prison': 'amenity=prison',
    }],
    ['civic', theme.officeIconColor, {
        'diplomatic': 'office=diplomatic & diplomatic=embassy',
        'consulate': 'office=diplomatic & diplomatic=consulate',
    }],
    ['civic', theme.shopIconColor, {
        'marketplace': 'amenity=marketplace',
    }],
    ['civic', theme.defaultIconColor, {
        'place-6': 'amenity=childcare|nursing_home',
    }],

    ['landmark', theme.amenityIconColor, {
        'museum': 'tourism=museum',
        'theatre': 'amenity=theatre',
        'viewpoint': 'tourism=viewpoint',
        'arts_centre': 'amenity=arts_centre',
        'cinema': 'amenity=cinema',
        'art': 'tourism=gallery',
        'artwork': 'tourism=artwork',
    }],
    ['landmark', theme.religionIconColor, {
        'buddhist': 'amenity=place_of_worship & religion=buddhist',
        'christian': 'amenity=place_of_worship & religion=christian',
        'hinduist': 'amenity=place_of_worship & religion=hindu',
        'jewish': 'amenity=place_of_worship & religion=jewish',
        'muslim': 'amenity=place_of_worship & religion=muslim',
        'shintoist': 'amenity=place_of_worship & religion=shinto',
        'sikhist': 'amenity=place_of_worship & religion=sikh',
        'taoist': 'amenity=place_of_worship & religion=taoist',
    }],
    ['landmark', theme.historyIconColor, {
        'castle': 'historic=castle',
        'palace': 'historic=castle & castle_type=palace|stately',
        'manor': ['historic=manor', 'historic=castle & castle_type=manor'],
        'historic_fort': 'historic=fort',
        'city_gate': 'historic=city_gate',
        'monument': 'historic=monument',
        'archaeological_site': 'historic=archaeological_site',
        'obelisk': 'man_made=obelisk',
        'statue': ['historic=memorial & memorial=statue', 'tourism=artwork & artwork_type=statue'],
    }],
    ['landmark', theme.manMadeIconColor, {
        'lighthouse': 'man_made=lighthouse',
        'windmill': 'man_made=windmill',
        'tower_bell_tower': 'man_made=tower & tower:type=bell_tower',
        'tower_observation': 'man_made=tower & tower:type=observation|watchtower',
        'tower_defensive': 'man_made=tower & tower:type=defensive',
        'water_tower': 'man_made=water_tower',
        'telescope_dome': 'man_made=telescope & telescope:type=optical',
        'telescope_dish': 'man_made=telescope & telescope:type=radio',
    }],
    ['landmark', theme.waterIconColor, {
        'waterfall': 'waterway=waterfall',
        'spring': 'natural=spring',
        'place-6': 'waterway=dam',
    }],
    ['landmark', theme.defaultIconColor, {
        'cave': 'natural=cave_entrance',
        'saddle': 'natural=saddle',
    }],

    ['transport', theme.transportationIconColor, {
        'bus_stop': 'highway=bus_stop',
        'parking': 'amenity=parking',
        'fuel': 'amenity=fuel',
        'charging_station': 'amenity=charging_station',
        'taxi': 'amenity=taxi',
        'rental_bicycle': 'amenity=bicycle_rental',
        'rental_car': 'amenity=car_rental',
        'boat_rental': 'amenity=boat_rental',
    }],

    ['commerce', theme.gastronomyIconColor, {
        'restaurant': 'amenity=restaurant|food_court',
        'cafe': 'amenity=cafe',
        'bar': 'amenity=bar',
        'pub': 'amenity=pub',
        'biergarten': 'amenity=biergarten',
        'fast_food': 'amenity=fast_food',
        'ice_cream': 'amenity=ice_cream',
    }],
    ['commerce', theme.accommodationIconColor, {
        'hotel': 'tourism=hotel',
        'hostel': 'tourism=hostel',
        'guest_house': 'tourism=guest_house',
        'motel': 'tourism=motel',
        'alpinehut': 'tourism=alpine_hut',
        'wilderness_hut': 'tourism=wilderness_hut',
        'camping': 'tourism=camp_site',
        'caravan_park': 'tourism=caravan_site',
        'chalet': 'tourism=chalet',
        'apartment': 'tourism=apartment',
    }],
    ['commerce', theme.healthIconColor, {
        'dentist': 'amenity=dentist',
        'veterinary': 'amenity=veterinary',
    }],
    ['commerce', theme.amenityPublicBathIconColor, {
        'public_bath': 'amenity=public_bath',
    }],
    ['commerce', theme.leisureIconColor, {
        'water_park': ['leisure=water_park|swimming_area', 'leisure=sports_centre & sport=swimming'],
        'beach_resort': 'leisure=beach_resort',
        'golf': 'leisure=golf_course',
        'miniature_golf': 'leisure=miniature_golf',
        'bowling_alley': 'leisure=bowling_alley',
        'amusement_arcade': 'leisure=amusement_arcade',
        'fitness': 'leisure=fitness_centre|fitness_station',
        'sauna': 'leisure=sauna',
        'massage': 'shop=massage',
    }],
    ['commerce', theme.amenityIconColor, {
        'bank': 'amenity=bank',
        'bureau_de_change': 'amenity=bureau_de_change',
        'nightclub': 'amenity=nightclub',
        'casino': 'amenity=casino',
        'internet_cafe': 'amenity=internet_cafe',
        'car_wash': 'amenity=car_wash',
    }],
    // What people eat first, then the large shops, then the rest by name.
    ['commerce', theme.shopIconColor, {
        'supermarket': 'shop=supermarket',
        'convenience': 'shop=convenience',
        'bakery': 'shop=bakery',
        'butcher': 'shop=butcher',
        'greengrocer': 'shop=greengrocer|farm',
        'seafood': 'shop=seafood',
        'dairy': 'shop=dairy',
        'deli': 'shop=deli',
        'confectionery': 'shop=confectionery|chocolate|pastry',
        'department_store': 'shop=department_store',
        'diy': 'shop=doityourself|hardware',
        'garden_centre': 'shop=garden_centre',
        'furniture': 'shop=furniture',
        'alcohol': 'shop=alcohol|wine',
        'art': 'shop=art',
        'bag': 'shop=bag',
        'beauty': 'shop=beauty',
        'bed': 'shop=bed',
        'beverages': 'shop=beverages',
        'bicycle': 'shop=bicycle',
        'bookmaker': 'shop=bookmaker',
        'car': 'shop=car',
        'car_parts': 'shop=car_parts',
        'car_repair': 'shop=car_repair',
        'carpet': 'shop=carpet',
        'charity': 'shop=charity',
        'chemist': 'shop=chemist',
        'clothes': 'shop=clothes|fashion',
        'coffee': 'shop=coffee',
        'computer': 'shop=computer',
        'copyshop': 'shop=copyshop',
        'electronics': 'shop=electronics',
        'fabric': 'shop=fabric',
        'florist': 'shop=florist',
        'gift': 'shop=gift',
        'hairdresser': 'shop=hairdresser',
        'hifi': 'shop=hifi',
        'houseware': 'shop=houseware',
        'interior_decoration': 'shop=interior_decoration',
        'jewelry': 'shop=jewelry|jewellery',
        'laundry': 'shop=laundry|dry_cleaning',
        'library': 'shop=books',
        'medical_supply': 'shop=medical_supply',
        'mobile_phone': 'shop=mobile_phone',
        'motorcycle': 'shop=motorcycle',
        'music': 'shop=music',
        'musical_instrument': 'shop=musical_instrument',
        'newsagent': 'shop=newsagent|kiosk',
        'optician': 'shop=optician',
        'outdoor': 'shop=outdoor',
        'paint': 'shop=paint',
        'perfumery': 'shop=perfumery|cosmetics',
        'pet': 'shop=pet',
        'photo': 'shop=photo|photo_studio|photography',
        'second_hand': 'shop=second_hand',
        'shoes': 'shop=shoes',
        'sports': 'shop=sports',
        'stationery': 'shop=stationery',
        'tea': 'shop=tea',
        'ticket': 'shop=ticket',
        'tobacco': 'shop=tobacco',
        'toys': 'shop=toys',
        'trade': 'shop=trade|wholesale',
        'travel_agency': 'shop=travel_agency',
        'tyres': 'shop=tyres',
        'variety_store': 'shop=variety_store',
        'vehicle_inspection': 'amenity=vehicle_inspection',
        'video': 'shop=video',
        'video_games': 'shop=video_games',
    }],

    ['detail', theme.amenityIconColor, {
        'toilets': 'amenity=toilets',
        'drinking_water': 'amenity=drinking_water',
        'atm': 'amenity=atm',
        'public_transport_tickets': 'amenity=vending_machine & vending=public_transport_tickets',
        'parking_tickets': 'amenity=vending_machine & vending=parking_tickets',
        'post_box': 'amenity=post_box',
        'telephone': 'amenity=telephone',
        'public_bookcase': 'amenity=public_bookcase',
        'shower': 'amenity=shower',
        'bbq': 'amenity=bbq',
        'firepit': 'leisure=firepit',
        'bicycle_repair_station': 'amenity=bicycle_repair_station',
        'recycling': 'amenity=recycling',
        'excrement_bags': 'amenity=vending_machine & vending=excrement_bags',
        'waste_basket': 'amenity=waste_basket',
        'waste_disposal': 'amenity=waste_disposal',
    }],
    ['detail', theme.leisureIconColor, {
        'playground': 'leisure=playground',
        'picnic': 'tourism=picnic_site',
        'outdoor_seating': 'leisure=outdoor_seating',
        'dog_park': 'leisure=dog_park',
        'bird_hide': 'leisure=bird_hide',
        'fishing': 'leisure=fishing',
        'leisure_golf_pin': 'golf=pin',
    }],
    ['detail', theme.historyIconColor, {
        'memorial': 'historic=memorial',
        'bust': ['historic=memorial & memorial=bust', 'tourism=artwork & artwork_type=bust'],
        'plaque': 'historic=memorial & memorial=plaque|blue_plaque',
        'stone': 'historic=memorial & memorial=stone',
        'wayside_shrine': 'historic=wayside_shrine',
    }],
    ['detail', theme.waterIconColor, {
        'fountain': 'amenity=fountain',
        'ford': 'ford=yes|stepping_stones',
    }],
    ['detail', theme.transportationIconColor, {
        'parking_subtle': 'amenity=parking & parking=lane|street_side',
        'parking_entrance_multistorey': 'amenity=parking_entrance & parking=multi-storey',
        'parking_entrance_underground': 'amenity=parking_entrance & parking=underground',
        'motorcycle_parking': 'amenity=motorcycle_parking',
        'bicycle_parking': 'amenity=bicycle_parking',
        'elevator': 'highway=elevator',
        'slipway': 'leisure=slipway',
    }],
    ['detail', theme.accommodationIconColor, {
        'toll_booth': 'barrier=toll_booth',
    }],
    ['detail', theme.manMadeIconColor, {
        'communication_tower': 'man_made=communications_tower',
        'tower_cooling': 'man_made=tower & tower:type=cooling',
        'tower_cantilever_communication': 'man_made=tower & tower:type=communication',
        'tower_lattice_communication':
            'man_made=tower & tower:type=communication & tower:construction=lattice',
        'tower_lighting': 'man_made=tower & tower:type=lighting',
        'tower_lattice_lighting':
            'man_made=tower & tower:type=lighting & tower:construction=lattice',
        'tower_dish': 'man_made=tower & tower:construction=dish',
        'tower_dome': 'man_made=tower & tower:construction=dome',
        'tower_lattice': 'man_made=tower & tower:construction=lattice',
        'tower_generic': 'man_made=tower',
        'mast_communications': 'man_made=mast & tower:type=communication',
        'mast_lighting': 'man_made=mast & tower:type=lighting',
        'mast': 'man_made=mast',
        'generator_wind': ['power=generator & generator:source=wind', 'generator:method=wind_turbine'],
        'chimney': 'man_made=chimney',
        'crane': 'man_made=crane',
        'storage_tank': 'man_made=storage_tank|silo',
        'christian': ['man_made=cross', 'historic=wayside_cross'],
        'bunker': 'military=bunker',
        'hunting_stand': 'amenity=hunting_stand',
        'column': 'advertising=column',
    }],
    ['detail', theme.defaultIconColor, {
        'shelter': 'amenity=shelter',
        'bench': 'amenity=bench',
        'picnic': 'leisure=picnic_table',
        'map': 'tourism=information & information=map|tactile_map',
        'board': 'tourism=information & information=board',
        'guidepost': 'tourism=information & information=guidepost',
        'terminal': 'tourism=information & information=terminal',
        'audioguide': 'tourism=information & information=audioguide',
        'traffic_light': 'highway=traffic_signals',
        'level_crossing': 'railway=level_crossing|crossing',
        'gate': 'barrier=gate|bollard|block|log|turnstile',
        'lift_gate': 'barrier=lift_gate|swing_gate',
        'kissing_gate': 'barrier=kissing_gate',
        'stile': 'barrier=stile',
        'cycle_barrier': 'barrier=cycle_barrier',
        'motorcycle_barrier': 'barrier=motorcycle_barrier',
        'full-height_turnstile': 'barrier=full-height_turnstile',
        'barrier_cattle_grid': 'barrier=cattle_grid',
        'entrance': 'entrance & access=no',
        'place-6': 'waterway=weir|lock_gate',
    }],
];

/**
 * What a class asks for, as `POINTS` writes it, spelled out: the alternatives, each the
 * conditions that must all hold, each condition a key and the value it must have, if any.
 */
function alternatives(asked) {
    return [asked].flat().flatMap((tags) => tags.split(' & ').reduce((held, tag) => {
        const [key, values] = tag.split('=');
        const conditions = values ? values.split('|').map((value) => [key, value]) : [[key]];
        return held.flatMap((before) => conditions.map((condition) => [...before, condition]));
    }, [[]]));
}

/** How many conditions the most demanding of some alternatives holds a point to. */
function narrowness(alternatives) {
    return Math.max(...alternatives.map((conditions) => conditions.length));
}

/** Some alternatives as the filter of a directive. */
function asFilter(alternatives) {
    const all = (operator, parts) => parts.length > 1 ? [operator, ...parts] : parts[0];
    return all('any', alternatives.map((conditions) => all('all', conditions.map(
        ([key, value]) => value ? ['==', ['get', key], value] : ['has', key]
    ))));
}

export default asLayerObject({
    id: 'point_icon',
    type: 'symbol',
    sourceLayer: 'point',
    // The points mapped as nodes, those placed on the areas that are places, and the cities,
    // which are named from the zoom their piece of the screen has room for them and are derived
    // apart for it. The zoom a place is named from is already its zoom range, so every zoom reads
    // the same three collections, from zoom 0, where the continents and the oceans are all there
    // is, and from 2 for the cities, which no zoom before names.
    sourceQueries: [
        {"minzoom": 0, "maxzoom": 20, "from": "point.node", "drawable": true},
        {"minzoom": 0, "maxzoom": 20, "from": "point.area", "drawable": true},
        {"minzoom": 2, "maxzoom": 20, "from": "point.city", "drawable": true},
    ],
    // The element each icon was drawn from, carried for whoever reads the tile rather than for the
    // map: nothing here draws with either, and a click on a point has nowhere else to learn what
    // it was drawn from. Every other attribute a tile carries is read off the style, so these are
    // the ones that have to be asked for.
    //
    // Two of them and not one, because a node, a way and a relation can share a number: they are
    // numbered from separate sequences, and this layer has drawn from all three since `point.sql`
    // began deriving a point for the places mapped as areas. `osm_id` on its own names up to three
    // things.
    //
    // The identifier is not free, and is the worst case for a tile: it is unique, so it neither
    // repeats within the layer nor compresses, and it is paid once per feature rather than once
    // per class. The z16 tile over the old town of Zurich carries 1051 points and grows from 12.4
    // to 20.9 KB gzipped, about eight bytes each. `osm_type` is the opposite case and costs almost
    // nothing beside it: three distinct values over the whole layer, held once in the tile's value
    // table with an index per feature. Both are carried from 16 because that is where this layer
    // draws, so the zooms below are unchanged.
    //
    // And the names in the reader's languages, as every layer that letters a name but the streets'
    // asks for them. The places carry them in this source layer at every zoom, so the points of
    // interest carry theirs anyway; what OpenStreetMap translates among them is mostly what a
    // visitor knows by its name in their own language -- a cathedral, a museum, a station -- and
    // a shop has none.
    attributes: ['osm_id', 'osm_type', ...TRANSLATIONS],
    // From zoom 16 and not 14. This layer draws two hundred classes of point, and at 14 a city
    // centre came out as a field of icons with the streets underneath them: the roads, the
    // buildings and the street names were all there and none of them could be read. Raising it
    // also empties the tiles at 14 and 15, because the attributes a tile carries are the ones the
    // style reads at that zoom.
    'minzoom': 16,
    layout: {
        'icon-anchor': 'bottom',
        'text-font': ['Noto Sans Regular'],
        'text-size': 12,
        'text-field': ['get', 'name'],
        'text-anchor': 'top',
        'text-optional': true,
        'text-max-width': 5,
    },
    paint: {
        'icon-halo-color': theme.pointIconHaloColor,
        'icon-halo-width': 1,
        // The icon carries the hue and the label does not. Every directive used to set its label in
        // its own class colour, which put two hundred and fifty six names on the map in sixteen
        // hues, four of them too pale against their halo for text that size: a bright blue that
        // reads as a station at icon size is a bright blue that cannot be read as a word. A graphic
        // has to clear 3:1 and a letter 4.5:1, so the two part company here. The category is said
        // once, by the icon standing over the name, and saying it twice was costing the name.
        'text-color': theme.pointTextColor,
        'text-halo-width': 1.5,
        'text-halo-blur': 0.5,
        'text-halo-color': theme.pointTextHaloColor,
    },
    directives: withSymbolSortKeys(arriving(POINTS
        .flatMap(([band, color, icons]) => Object.entries(icons)
            .map(([icon, asked]) => ({band, color, icon, asked: alternatives(asked)})))
        // The layer draws a point as the first directive it meets asks, so the narrowest come
        // first: a statue before an artwork, a cooling tower before a tower.
        .sort((a, b) => narrowness(b.asked) - narrowness(a.asked))
        .map(({band, color, icon, asked}) => ({
            'filter': asFilter(asked),
            'icon-image': icon,
            'priority': PRIORITY[band],
            'icon-color': color,
        }))
    )),
});
