//! Who travels, and how fast a way lets them.
//!
//! A profile reads a way's tags and answers a speed in each direction, or that it may not
//! go that way. That is all a profile is here: the speed becomes a travel time per edge when
//! the graph is built, and the time is the weight the hierarchy is customized with.
//!
//! The road class sets a speed, `maxspeed` lowers or raises it for cars, the access tags close
//! a way, and one-way rules apply to the vehicles they bind. A bicycle is pushed where it may
//! not be ridden and a walker may go. Turn restrictions, barriers and ferries are not read yet.
//!
//! Most of the speeds by class, and nine tenths of a limit as what a car drives under it, are
//! the defaults of [GraphHopper](https://github.com/graphhopper/graphhopper)'s car and bike
//! models (Apache-2.0); the values of an access tag that close a way are those
//! [OSRM](https://github.com/Project-OSRM/osrm-backend)'s profiles read. The rules that apply them are this module's.
//!
//! The speed a way allows is its speed on the flat. Where the graph knows the ground's
//! elevation, [`Profile::duration`] bends it by the gradient: a walker follows Tobler's
//! hiking function, a cyclist keeps the same effort and so slows uphill and speeds up down,
//! and a car is taken to keep its speed.

use std::fmt;
use std::str::FromStr;

/// A way of travelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Profile {
    Car,
    Bike,
    Foot,
}

/// A speed in km/h in each direction of a way, as drawn; zero where the profile may not go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Speeds {
    pub forward: u8,
    pub backward: u8,
}

impl Speeds {
    /// Whether the profile may use the way in either direction.
    #[must_use]
    pub fn is_open(self) -> bool {
        self.forward > 0 || self.backward > 0
    }
}

impl Profile {
    /// Every profile, in the order an archive's name and a graph's weight columns use.
    pub const ALL: [Profile; 3] = [Profile::Car, Profile::Bike, Profile::Foot];

    /// Seconds to cover a stretch `length` metres long that climbs `rise` metres (falls,
    /// where negative), on a way whose speed on the flat is `speed` km/h.
    #[must_use]
    pub fn duration(self, speed: u8, length: f64, rise: f64) -> f64 {
        if length <= 0.0 {
            return 0.0;
        }
        // A metre of road climbing more than a metre is the elevation model, not the road.
        let gradient = (rise / length).clamp(-1.0, 1.0);
        let flat = f64::from(speed);
        let speed = match self {
            Profile::Car => flat,
            // A bicycle pushed climbs and descends as its walker does.
            Profile::Bike if speed <= PUSHED => flat * tobler(gradient) / tobler(0.0),
            Profile::Bike => (flat * cycling(gradient) / cycling(0.0)).clamp(3.0, 40.0),
            Profile::Foot => flat * tobler(gradient) / tobler(0.0),
        };
        length * 3.6 / speed
    }

    /// The profile's position in [`Profile::ALL`].
    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Profile::Car => 0,
            Profile::Bike => 1,
            Profile::Foot => 2,
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Profile::Car => "car",
            Profile::Bike => "bike",
            Profile::Foot => "foot",
        }
    }

    /// The speeds a way with these tags allows, given a lookup of its tags.
    pub fn speeds<'a>(self, tag: &dyn Fn(&str) -> Option<&'a str>) -> Speeds {
        let Some(highway) = tag("highway") else {
            return Speeds::default();
        };
        if tag("area") == Some("yes") {
            return Speeds::default();
        }
        let speed = match self {
            Profile::Car => car(highway, tag),
            Profile::Bike => bike(highway, tag),
            Profile::Foot => foot(highway, tag),
        };
        let (forward, backward) = match (speed, self.oneway(highway, tag)) {
            (None, _) => (0, 0),
            (Some(speed), Oneway::No) => (speed, speed),
            (Some(speed), Oneway::Forward) => (speed, 0),
            (Some(speed), Oneway::Backward) => (0, speed),
        };
        // Whichever way a bicycle may not be ridden, it is pushed if it may be.
        let pushed = match self {
            Profile::Bike => pushed(highway, tag).unwrap_or(0),
            Profile::Car | Profile::Foot => 0,
        };
        let or_pushed = |ridden: u8| if ridden == 0 { pushed } else { ridden };
        Speeds {
            forward: or_pushed(forward),
            backward: or_pushed(backward),
        }
    }

    fn oneway<'a>(self, highway: &str, tag: &dyn Fn(&str) -> Option<&'a str>) -> Oneway {
        if self == Profile::Foot {
            return Oneway::No;
        }
        if self == Profile::Bike
            && (tag("oneway:bicycle") == Some("no")
                || tag("cycleway").is_some_and(|value| value.starts_with("opposite")))
        {
            return Oneway::No;
        }
        match tag("oneway") {
            Some("yes" | "true" | "1") => Oneway::Forward,
            Some("-1" | "reverse") => Oneway::Backward,
            Some("no" | "false" | "0") => Oneway::No,
            _ if matches!(tag("junction"), Some("roundabout" | "circular")) => Oneway::Forward,
            _ if highway == "motorway" => Oneway::Forward,
            _ => Oneway::No,
        }
    }
}

impl Profile {
    /// The classes of road the profile takes on a way that says nothing but its `highway`:
    /// what a reader may choose between for this profile. Read off the speeds themselves, so
    /// the two cannot disagree.
    #[must_use]
    pub fn classes(self) -> Vec<Class> {
        Class::ALL
            .into_iter()
            .filter(|&class| {
                HIGHWAYS.iter().any(|&(highway, of)| {
                    of == class
                        && self
                            .speeds(&|key| (key == "highway").then_some(highway))
                            .is_open()
                })
            })
            .collect()
    }
}

/// What kind of road a way is, by its `highway` tag, in the few groups a reader chooses
/// between: which roads a circuit covers and walks on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    /// Motorways and their slip roads.
    Motorway,
    /// Trunk and primary roads.
    Main,
    /// Secondary and tertiary roads.
    Secondary,
    /// Residential and unclassified streets, living streets, roads of unknown class.
    Local,
    /// Access to a car park, a yard, a building.
    Service,
    /// Agricultural and forest tracks.
    Track,
    Cycleway,
    /// Footways, paths, pedestrian streets, bridleways and steps.
    Path,
}

/// Every `highway` value some profile takes, and its class: the one place the two meet.
const HIGHWAYS: [(&str, Class); 22] = [
    ("motorway", Class::Motorway),
    ("motorway_link", Class::Motorway),
    ("trunk", Class::Main),
    ("trunk_link", Class::Main),
    ("primary", Class::Main),
    ("primary_link", Class::Main),
    ("secondary", Class::Secondary),
    ("secondary_link", Class::Secondary),
    ("tertiary", Class::Secondary),
    ("tertiary_link", Class::Secondary),
    ("residential", Class::Local),
    ("unclassified", Class::Local),
    ("living_street", Class::Local),
    ("road", Class::Local),
    ("service", Class::Service),
    ("track", Class::Track),
    ("cycleway", Class::Cycleway),
    ("footway", Class::Path),
    ("path", Class::Path),
    ("pedestrian", Class::Path),
    ("bridleway", Class::Path),
    ("steps", Class::Path),
];

impl Class {
    /// Every class, in the order of their codes.
    pub const ALL: [Class; 8] = [
        Class::Motorway,
        Class::Main,
        Class::Secondary,
        Class::Local,
        Class::Service,
        Class::Track,
        Class::Cycleway,
        Class::Path,
    ];

    /// The class of a way tagged `highway=<highway>`, or `None` for a value no profile
    /// takes.
    #[must_use]
    pub fn of(highway: &str) -> Option<Class> {
        HIGHWAYS
            .iter()
            .find(|&&(value, _)| value == highway)
            .map(|&(_, class)| class)
    }

    /// The class's code in an archive: its position in [`Class::ALL`].
    #[must_use]
    pub fn code(self) -> u8 {
        self as u8
    }

    /// The class with this code, or `None` for a code no class has.
    #[must_use]
    pub fn from_code(code: u8) -> Option<Class> {
        Class::ALL.get(usize::from(code)).copied()
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Class::Motorway => "motorway",
            Class::Main => "main",
            Class::Secondary => "secondary",
            Class::Local => "local",
            Class::Service => "service",
            Class::Track => "track",
            Class::Cycleway => "cycleway",
            Class::Path => "path",
        }
    }
}

impl fmt::Display for Class {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

impl FromStr for Class {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Class::ALL
            .into_iter()
            .find(|class| class.name() == name)
            .ok_or_else(|| {
                let names: Vec<&str> = Class::ALL.iter().map(|class| class.name()).collect();
                format!("no road class is called {name}: {}", names.join(", "))
            })
    }
}

impl fmt::Display for Profile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

impl FromStr for Profile {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Profile::ALL
            .into_iter()
            .find(|profile| profile.name() == name)
            .ok_or_else(|| format!("no profile is called {name}: car, bike or foot"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Oneway {
    No,
    Forward,
    Backward,
}

/// Whether the access tags close a way to a profile, the most specific tag deciding.
fn closed<'a>(tag: &dyn Fn(&str) -> Option<&'a str>, keys: &[&str]) -> bool {
    // Most specific first: `motorcar=yes` reopens what `access=no` closed.
    for key in keys.iter().rev().chain(std::iter::once(&"access")) {
        match tag(key) {
            Some("yes" | "permissive" | "designated" | "destination" | "customers") => {
                return false;
            }
            Some("no" | "private" | "agricultural" | "forestry" | "delivery" | "use_sidepath") => {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn car<'a>(highway: &str, tag: &dyn Fn(&str) -> Option<&'a str>) -> Option<u8> {
    let default = match highway {
        "motorway" => 100,
        "trunk" => 80,
        "primary" => 65,
        "secondary" | "motorway_link" => 60,
        "tertiary" | "trunk_link" | "primary_link" | "secondary_link" => 50,
        "tertiary_link" => 40,
        "unclassified" | "residential" => 30,
        "service" | "road" => 20,
        "living_street" => 6,
        _ => return None,
    };
    if closed(tag, &["vehicle", "motor_vehicle", "motorcar"]) {
        return None;
    }
    let speed = tag("maxspeed")
        .and_then(limit)
        .filter(|limit| *limit > 0.0)
        // A limit is not a speed: traffic and bends keep a car below it.
        .map_or(f64::from(default), |limit| limit * 0.9);
    Some(clamp(speed))
}

/// A `maxspeed` in km/h: a bare number is, and one of miles says so, `30 mph`. `None` for a
/// value that is neither, such as `walk` or `DE:urban`.
fn limit(value: &str) -> Option<f64> {
    match value.trim().strip_suffix("mph") {
        Some(miles) => Some(miles.trim_end().parse::<f64>().ok()? * 1.609_344),
        None => value.trim().parse().ok(),
    }
}

fn bike<'a>(highway: &str, tag: &dyn Fn(&str) -> Option<&'a str>) -> Option<u8> {
    let invited = matches!(tag("bicycle"), Some("yes" | "designated" | "permissive"));
    let speed = match highway {
        "cycleway" | "primary" | "primary_link" | "secondary" | "secondary_link" | "tertiary"
        | "tertiary_link" | "trunk" | "trunk_link" => 18,
        "unclassified" | "residential" => 16,
        "service" => 14,
        "road" | "track" => 12,
        "path" | "living_street" => 10,
        "footway" | "pedestrian" | "bridleway" if invited => 10,
        "motorway" | "motorway_link" if invited => 18,
        _ => return None,
    };
    if tag("motorroad") == Some("yes") && !invited {
        return None;
    }
    if tag("bicycle") == Some("dismount") {
        return None;
    }
    if hard_trail(tag) && tag("bicycle") != Some("designated") {
        return None;
    }
    if closed(tag, &["vehicle", "bicycle"]) {
        return None;
    }
    let speed = match tag("tracktype") {
        Some("grade4" | "grade5") => speed.min(6),
        Some("grade3") => speed.min(10),
        _ => speed,
    };
    Some(speed)
}

/// Whether a way is a mountain trail, which is for walkers, as `GraphHopper`'s bike has it:
/// anything harder than a hiking path, or a single-track rated for mountain bikes past easy.
fn hard_trail<'a>(tag: &dyn Fn(&str) -> Option<&'a str>) -> bool {
    tag("sac_scale").is_some_and(|scale| scale != "hiking")
        || tag("mtb:scale").is_some_and(|scale| scale.trim_end_matches(['+', '-']) > "1")
}

/// The speed a bicycle is pushed at, in km/h: a walker's with a bicycle in hand, as
/// `GraphHopper` and `OSRM` have it. No ridden speed is this low, which is how
/// [`Profile::duration`] knows a pushed stretch.
const PUSHED: u8 = 4;

/// The speed a bicycle is pushed at on a way, or `None` where it may not be: someone
/// pushing a bicycle is a walker, and goes where the walker's profile does -- a footway, a
/// pedestrian street, steps, a one-way street against its direction.
///
/// Not where the way sends bicycles away by name: `bicycle=no` is read as `GraphHopper`
/// reads it, closed, and a road tagged `use_sidepath` has a path beside it that is the way. Nor
/// up a mountain trail, where a bicycle is carried.
///
/// Without this a cyclist's roads fall apart wherever cycle tracks meet at a crossing
/// drawn as a footway, or a bridge's only path is one: measured on the planet's archive
/// against OSRM, 33 of 71 routes over three times the straight line were such detours, and
/// Minsk, whose roads say `use_sidepath` beside plain footways, had no route across it.
fn pushed<'a>(highway: &str, tag: &dyn Fn(&str) -> Option<&'a str>) -> Option<u8> {
    if matches!(tag("bicycle"), Some("no" | "private" | "use_sidepath")) || hard_trail(tag) {
        return None;
    }
    // Carried on steps, at half the pace.
    foot(highway, tag).map(|_| {
        if highway == "steps" {
            PUSHED / 2
        } else {
            PUSHED
        }
    })
}

fn foot<'a>(highway: &str, tag: &dyn Fn(&str) -> Option<&'a str>) -> Option<u8> {
    let speed = match highway {
        "footway" | "path" | "pedestrian" | "track" | "living_street" | "residential"
        | "service" | "unclassified" | "tertiary" | "tertiary_link" | "secondary"
        | "secondary_link" | "primary" | "primary_link" | "trunk" | "trunk_link" | "road"
        | "cycleway" | "bridleway" => 5,
        "steps" => 3,
        _ => return None,
    };
    if tag("motorroad") == Some("yes") {
        return None;
    }
    // Alpine routes need a rope and a guide, not a router.
    if tag("sac_scale").is_some_and(|scale| scale.contains("alpine")) {
        return None;
    }
    if closed(tag, &["foot"]) {
        return None;
    }
    Some(speed)
}

/// Tobler's hiking function: a walker's speed in km/h on a gradient, fastest slightly
/// downhill.
fn tobler(gradient: f64) -> f64 {
    6.0 * (-3.5 * (gradient + 0.05).abs()).exp()
}

/// A cyclist's speed in m/s on a gradient at a constant effort: the speed at which 150 W
/// balances rolling resistance, gravity and air drag, for 90 kg of rider and bicycle sitting
/// upright. The speed on the flat sets the scale; it is the ratio that matters.
fn cycling(gradient: f64) -> f64 {
    const POWER: f64 = 150.0;
    const WEIGHT: f64 = 90.0 * 9.81;
    const ROLLING: f64 = 0.008;
    // Half the air's density times the drag area of an upright rider.
    const DRAG: f64 = 0.5 * 1.2 * 0.5;
    // Power falls short of the balance below the speed, and exceeds it above: the one root
    // of an increasing function past its minimum, found by halving.
    let force = WEIGHT * (gradient + ROLLING);
    let (mut low, mut high) = (0.0, 40.0);
    for _ in 0..60 {
        let speed = f64::midpoint(low, high);
        if speed * force + DRAG * speed.powi(3) < POWER {
            low = speed;
        } else {
            high = speed;
        }
    }
    low
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 5..=120 first"
)]
fn clamp(speed: f64) -> u8 {
    speed.round().clamp(5.0, 120.0) as u8
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn speeds(profile: Profile, tags: &[(&str, &str)]) -> Speeds {
        let tags: HashMap<&str, &str> = tags.iter().copied().collect();
        profile.speeds(&|key| tags.get(key).copied())
    }

    #[test]
    fn a_motorway_is_one_way_for_cars_and_closed_to_walkers() {
        let motorway = [("highway", "motorway")];
        assert_eq!(
            speeds(Profile::Car, &motorway),
            Speeds {
                forward: 100,
                backward: 0
            }
        );
        assert!(!speeds(Profile::Foot, &motorway).is_open());
    }

    #[test]
    fn a_specific_tag_reopens_what_access_closed() {
        let tags = [("highway", "service"), ("access", "no"), ("foot", "yes")];
        assert!(speeds(Profile::Foot, &tags).is_open());
        assert!(!speeds(Profile::Car, &tags).is_open());
    }

    #[test]
    fn a_cyclist_may_ride_against_a_one_way_street_that_allows_it() {
        let tags = [
            ("highway", "residential"),
            ("oneway", "yes"),
            ("oneway:bicycle", "no"),
        ];
        assert_eq!(speeds(Profile::Bike, &tags).backward, 16);
        assert_eq!(speeds(Profile::Car, &tags).backward, 0);
    }

    #[test]
    fn a_climb_slows_walkers_and_cyclists_and_a_descent_speeds_cyclists() {
        let flat = Profile::Bike.duration(16, 1000.0, 0.0);
        assert!((flat - 225.0).abs() < 1e-9);
        assert!(Profile::Bike.duration(16, 1000.0, 50.0) > 2.0 * flat);
        assert!(Profile::Bike.duration(16, 1000.0, -50.0) < 0.7 * flat);
        let walk = Profile::Foot.duration(5, 1000.0, 0.0);
        assert!(Profile::Foot.duration(5, 1000.0, 100.0) > 1.3 * walk);
        assert!(Profile::Foot.duration(5, 1000.0, -30.0) < walk);
        assert!((Profile::Car.duration(50, 1000.0, 80.0) - 72.0).abs() < 1e-9);
    }

    #[test]
    fn a_bicycle_is_pushed_where_a_walker_goes_and_it_may_not_be_ridden() {
        let pushed = Speeds {
            forward: PUSHED,
            backward: PUSHED,
        };
        assert_eq!(speeds(Profile::Bike, &[("highway", "footway")]), pushed);
        assert_eq!(speeds(Profile::Bike, &[("highway", "pedestrian")]), pushed);
        let dismount = [("highway", "residential"), ("bicycle", "dismount")];
        assert_eq!(speeds(Profile::Bike, &dismount), pushed);
        assert!(speeds(Profile::Bike, &[("highway", "steps")]).forward < PUSHED);
        // Ridden where it is invited, as before.
        let invited = [("highway", "footway"), ("bicycle", "yes")];
        assert_eq!(speeds(Profile::Bike, &invited).forward, 10);
        // Against a one-way street, and not along a motorway, where no one walks.
        let oneway = [("highway", "residential"), ("oneway", "yes")];
        assert_eq!(
            speeds(Profile::Bike, &oneway),
            Speeds {
                forward: 16,
                backward: PUSHED
            }
        );
        assert!(!speeds(Profile::Bike, &[("highway", "motorway")]).is_open());
        // Not where bicycles are sent away by name, nor where walkers are.
        for value in ["no", "use_sidepath"] {
            let tags = [("highway", "primary"), ("bicycle", value)];
            assert!(!speeds(Profile::Bike, &tags).is_open(), "bicycle={value}");
        }
        let closed = [("highway", "footway"), ("foot", "no")];
        assert!(!speeds(Profile::Bike, &closed).is_open());
        // Pushed down a slope as a walker walks it, not as a cyclist rolls.
        let flat = Profile::Bike.duration(PUSHED, 1000.0, 0.0);
        assert!((flat - 900.0).abs() < 1e-9);
        assert!(Profile::Bike.duration(PUSHED, 1000.0, -200.0) > flat);
    }

    #[test]
    fn a_mountain_trail_is_for_walkers() {
        let trail = [("highway", "path"), ("sac_scale", "mountain_hiking")];
        assert!(!speeds(Profile::Bike, &trail).is_open());
        assert!(speeds(Profile::Foot, &trail).is_open());
        let alpine = [("highway", "path"), ("sac_scale", "alpine_hiking")];
        assert!(!speeds(Profile::Foot, &alpine).is_open());
        let hiking = [("highway", "path"), ("sac_scale", "hiking")];
        assert!(speeds(Profile::Bike, &hiking).is_open());
    }

    #[test]
    fn every_way_a_profile_takes_has_a_class() {
        // Every `highway` value in OpenStreetMap's wiki, taken by a profile at its most
        // invited: whatever opens has to have a class, or the import would drop it.
        let values = [
            "motorway",
            "trunk",
            "primary",
            "secondary",
            "tertiary",
            "unclassified",
            "residential",
            "motorway_link",
            "trunk_link",
            "primary_link",
            "secondary_link",
            "tertiary_link",
            "living_street",
            "service",
            "pedestrian",
            "track",
            "bus_guideway",
            "escape",
            "raceway",
            "road",
            "busway",
            "footway",
            "bridleway",
            "steps",
            "corridor",
            "path",
            "via_ferrata",
            "cycleway",
            "proposed",
            "construction",
            "platform",
        ];
        for value in values {
            for profile in Profile::ALL {
                let tags = [("highway", value), ("bicycle", "yes")];
                if speeds(profile, &tags).is_open() {
                    assert!(Class::of(value).is_some(), "{profile} takes {value}");
                }
            }
        }
    }

    #[test]
    fn a_profile_offers_the_classes_it_takes() {
        use Class::{Cycleway, Local, Main, Motorway, Path, Secondary, Service, Track};
        assert_eq!(
            Profile::Car.classes(),
            [Motorway, Main, Secondary, Local, Service]
        );
        let slow = [Main, Secondary, Local, Service, Track, Cycleway, Path];
        assert_eq!(Profile::Bike.classes(), slow);
        assert_eq!(Profile::Foot.classes(), slow);
        for class in Class::ALL {
            assert_eq!(Class::from_code(class.code()), Some(class));
            assert_eq!(class.name().parse(), Ok(class));
        }
    }

    #[test]
    fn a_limit_sets_a_cars_speed_below_it() {
        let tags = [("highway", "primary"), ("maxspeed", "80")];
        assert_eq!(speeds(Profile::Car, &tags).forward, 72);
        // As Britain and America write one: 60 mph is 97 km/h.
        for miles in ["60 mph", "60mph"] {
            let tags = [("highway", "primary"), ("maxspeed", miles)];
            assert_eq!(speeds(Profile::Car, &tags).forward, 87, "{miles}");
        }
        let unread = [("highway", "primary"), ("maxspeed", "walk")];
        assert_eq!(speeds(Profile::Car, &unread).forward, 65);
    }
}
