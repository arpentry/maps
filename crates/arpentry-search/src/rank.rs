//! Deciding which Springfield goes first.
//!
//! Retrieval is the easy half. On the Swiss extract `hauptstrasse` names five thousand
//! streets, and an index that answers with five thousand results has not done the job. So
//! three terms decide the order, and only the first is computed at build time:
//!
//! - **prominence**, the zoom the map first writes the name at, which is already the
//!   answer to how much a name matters and is what the postings are ordered by;
//! - **proximity**, how far it is from where the reader is looking;
//! - **match quality**, how much of what they typed it actually matched.
//!
//! A query read as a name and a place -- `dieci lausanne` -- is ranked by the same three,
//! with proximity measured from the place rather than from the reader, and by two more:
//!
//! - **reading**, a penalty for having split the query at all, so that where the whole of
//!   it is a name -- `route de lausanne` -- the name wins;
//! - **place**, a cost for standing outside the place named that grows with the distance
//!   from it. The reader said where they mean, so being there outweighs how well the name
//!   matched: `dieci lausanne` answers with the *10' Dieci* in Lausanne before the *Dieci*
//!   in Vevey, though the second is the better match for `dieci`. Standing in it is read
//!   off the entry's municipality, which is the evidence Nominatim reads off an address.
//!
//! The weights are values, not constants, so they tune against a query set without
//! rebuilding the archive. **Nobody can judge a ranking by looking at a few results and
//! nodding**: the query set comes first, and these defaults are a starting point for it to
//! argue with rather than a settled answer.

use crate::entry::{Entry, Kind};
use crate::normalize::normalize;
use crate::query::Viewport;

/// How well what was typed matched what was found, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Match {
    /// The whole name, typed out.
    Exact,
    /// The start of the whole name: `bahnhofstr` for *Bahnhofstrasse*.
    Name,
    /// The start of a word of the name: `gare` for *Rue de la Gare*.
    Term,
    /// A word one edit away from one of the name's.
    Fuzzy,
}

impl Match {
    /// What this quality is worth, from one down.
    fn weight(self) -> f64 {
        match self {
            Self::Exact => 1.0,
            Self::Name => 0.8,
            Self::Term => 0.55,
            Self::Fuzzy => 0.25,
        }
    }
}

/// The deepest zoom a name is labelled at, which is where prominence stops telling them
/// apart: past it every name is a side street.
const HORIZON: f64 = 20.0;

/// What each term of the ranking is worth.
///
/// One place, so that tuning is one edit and a query away rather than a rebuild.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Weights {
    /// How much it matters that the map writes this name early.
    pub prominence: f64,
    /// How much it matters that it is near where the reader is looking.
    pub proximity: f64,
    /// How much it matters that they typed the whole of it.
    pub quality: f64,
    /// How much it matters what kind of thing it is. Weak on purpose: it breaks ties
    /// between a village and the bus stop named after it, and should decide nothing else.
    pub kind: f64,
    /// What reading the query as a name and a place costs against reading it as one name.
    pub reading: f64,
    /// What standing outside the place the query named costs, at its most: nothing for an
    /// answer in it, and more the further outside it stands.
    pub place: f64,
}

impl Default for Weights {
    /// Match quality first, because a reader who typed a whole name meant it. Then
    /// prominence, and proximity at less than half its weight.
    ///
    /// **Proximity is the weakest of the three on purpose**, and it was not always: with the
    /// three even, the query set answered `bern` from Geneva with Bernex, a suburb five
    /// kilometres away, and `gen` with a Lausanne shop rather than Genève. Being under the
    /// cursor is worth something and it is not worth more than being a city. These are the
    /// numbers that set answers right, which is the whole reason the query set is written
    /// before the ranking is believed.
    ///
    /// A split reading costs what one step of match quality is worth, from a whole name to
    /// the start of one, so that `route de lausanne` typed out is the street and not
    /// something beginning *route de* around Lausanne.
    ///
    /// Standing outside the place named costs up to more than the widest step of quality,
    /// from a whole name to a word of one, so that a neighbouring town's answer comes after
    /// the named town's however well it matched -- the order is where, then how well, as
    /// Carmen stacks a place over the matches inside it -- while still coming, because a
    /// reader who typed *near Lausanne* has not said *not in Pully*.
    fn default() -> Self {
        Self {
            prominence: 1.5,
            proximity: 0.6,
            quality: 1.5,
            kind: 0.25,
            reading: 0.3,
            place: 2.0,
        }
    }
}

/// A place a query named, as ranking needs it: the surroundings it means, and every key
/// the place is called by.
#[derive(Debug, Clone)]
pub(crate) struct Near {
    /// The viewport the answers are searched and ranked from.
    pub(crate) around: Viewport,
    keys: Vec<String>,
}

impl Near {
    pub(crate) fn new(place: &Entry) -> Self {
        Self {
            around: Viewport::around(place),
            keys: place.names.iter().map(|name| normalize(name)).collect(),
        }
    }

    /// Whether an entry stands in this place.
    ///
    /// Against the place's own names rather than what was typed, so that `dieci laus` and
    /// `dieci genf` count the municipality `Lausanne` and `Genève` as the place meant.
    fn holds(&self, entry: &Entry) -> bool {
        entry
            .locality
            .as_deref()
            .is_some_and(|locality| self.keys.contains(&normalize(locality)))
    }
}

/// What an entry scores as the name part of a query that named a place.
///
/// What it would score searched from the place, less the cost of the reading, less the cost
/// of standing outside the place. An answer in the place pays only the first, so the name
/// and the place are ranked on the same scale as the whole name read alone.
pub(crate) fn score_near(entry: &Entry, quality: Match, near: &Near, weights: &Weights) -> f64 {
    let closeness = if near.holds(entry) {
        1.0
    } else {
        nearness(entry.point, &near.around)
    };
    score(entry, quality, &near.around, weights)
        - weights.reading
        - weights.place * (1.0 - closeness)
}

/// What a kind is worth as a prior: asked for a bare name, a reader more often means the
/// village than the bus stop named after it, and more often the town than the region of the
/// same name around it -- `bern` is the city far more often than the canton.
fn prior(kind: Kind) -> f64 {
    match kind {
        Kind::Place => 1.0,
        Kind::Natural => 0.8,
        Kind::Administrative | Kind::Street => 0.7,
        Kind::Poi => 0.5,
        Kind::Other => 0.4,
    }
}

/// How near a point is to a viewport's anchor, from one on it down towards nothing: a tile's
/// width away is worth half, and it falls off as a hyperbola. `score` has why.
fn nearness(point: [f64; 2], viewport: &Viewport) -> f64 {
    let anchor = viewport.anchor();
    let (dx, dy) = (point[0] - anchor[0], point[1] - anchor[1]);
    1.0 / (1.0 + dx.hypot(dy) / viewport.across())
}

/// What an entry scores for this query. Higher is better, and the number means nothing
/// except against the others of one query.
pub(crate) fn score(entry: &Entry, quality: Match, viewport: &Viewport, weights: &Weights) -> f64 {
    let prominence = (HORIZON - f64::from(entry.prominence).min(HORIZON)) / HORIZON;

    // Distance from the anchor -- the reader themself when they are on screen, which is
    // what answers `pizza` with the pizzerias near them rather than near the middle of
    // whatever they are looking at. `Viewport::anchor` has the rule.
    //
    // A tile's width away is worth half of being on it, and it falls off as a hyperbola
    // rather than an exponential so that the tail stays worth something: a place a hundred
    // kilometres off is further than one next door and is not infinitely further, which is
    // what an exponential says by the second tile and what put a suburb above a capital.
    // The scale widens with the zoom, so a reader looking at a country ranks a whole
    // country as near and leaves the order to prominence -- which is the tier gate's old
    // job, done as a slope instead of a cliff.
    let proximity = nearness(entry.point, viewport);

    weights.prominence * prominence
        + weights.proximity * proximity
        + weights.quality * quality.weight()
        + weights.kind * prior(entry.kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::Details;

    fn entry(prominence: u8, point: [f64; 2], kind: Kind) -> Entry {
        Entry {
            names: vec!["Springfield".to_owned()],
            point,
            kind,
            prominence,
            locality: None,
            feature: 1,
            details: Details::default(),
        }
    }

    const HERE: Viewport = Viewport {
        centre: [0.0, 0.0],
        zoom: 12,
        reader: None,
    };

    #[test]
    fn the_nearer_of_two_alike_goes_first() {
        let near = entry(12, [1000.0, 0.0], Kind::Place);
        let far = entry(12, [2_000_000.0, 0.0], Kind::Place);
        let weights = Weights::default();
        assert!(
            score(&near, Match::Term, &HERE, &weights) > score(&far, Match::Term, &HERE, &weights)
        );
    }

    #[test]
    fn a_name_the_map_writes_early_beats_one_it_writes_late() {
        let city = entry(6, [1000.0, 0.0], Kind::Place);
        let street = entry(16, [1000.0, 0.0], Kind::Place);
        let weights = Weights::default();
        assert!(
            score(&city, Match::Term, &HERE, &weights)
                > score(&street, Match::Term, &HERE, &weights)
        );
    }

    #[test]
    fn typing_the_whole_name_beats_typing_the_start_of_a_word() {
        let one = entry(12, [0.0, 0.0], Kind::Place);
        let weights = Weights::default();
        assert!(
            score(&one, Match::Exact, &HERE, &weights) > score(&one, Match::Term, &HERE, &weights)
        );
        assert!(
            score(&one, Match::Term, &HERE, &weights) > score(&one, Match::Fuzzy, &HERE, &weights)
        );
    }

    #[test]
    fn the_kind_breaks_a_tie_and_nothing_more() {
        let village = entry(12, [0.0, 0.0], Kind::Place);
        let stop = entry(12, [0.0, 0.0], Kind::Poi);
        let weights = Weights::default();
        assert!(
            score(&village, Match::Term, &HERE, &weights)
                > score(&stop, Match::Term, &HERE, &weights)
        );

        // But a far village does not outrank a near stop on the prior alone.
        let far = entry(12, [5_000_000.0, 0.0], Kind::Place);
        assert!(
            score(&stop, Match::Term, &HERE, &weights) > score(&far, Match::Term, &HERE, &weights)
        );
    }

    #[test]
    fn weights_change_the_order_without_touching_the_archive() {
        let near_street = entry(16, [1000.0, 0.0], Kind::Street);
        let far_city = entry(4, [3_000_000.0, 0.0], Kind::Place);
        let proximity = Weights {
            proximity: 8.0,
            ..Weights::default()
        };
        let prominence = Weights {
            prominence: 8.0,
            ..Weights::default()
        };
        assert!(
            score(&near_street, Match::Term, &HERE, &proximity)
                > score(&far_city, Match::Term, &HERE, &proximity)
        );
        assert!(
            score(&far_city, Match::Term, &HERE, &prominence)
                > score(&near_street, Match::Term, &HERE, &prominence)
        );
    }
}
