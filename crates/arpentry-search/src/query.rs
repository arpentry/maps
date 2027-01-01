//! What a reader asks, and what they are told.

use crate::details::Details;
use crate::entry::{Entry, Kind};
use crate::rank::Weights;

/// Where the reader is looking, and where the reader is.
///
/// A query carries one because the answer depends on all of it: the centre and the reader
/// decide which `rue du village` was meant, and the zoom decides how far off an answer may
/// be before it stops counting as near.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// The centre of the map, in Web Mercator metres.
    pub centre: [f64; 2],
    /// The zoom the map is drawn at.
    pub zoom: u8,
    /// Where the reader themself is, in Web Mercator metres, when anyone knows.
    ///
    /// Distinct from `centre` on purpose, and not the same fact: a reader in Lausanne
    /// looking at Tokyo has both, and they are not interchangeable. `None` is the honest
    /// answer for a request that did not say, and costs only [`anchor`](Self::anchor)
    /// falling back to the centre.
    pub reader: Option<[f64; 2]>,
}

impl Viewport {
    /// A viewport at a point and a zoom, by a reader who has not said where they are.
    #[must_use]
    pub fn new(centre: [f64; 2], zoom: u8) -> Self {
        Self {
            centre,
            zoom,
            reader: None,
        }
    }

    /// The same viewport, by a reader who is at this point.
    #[must_use]
    pub fn with_reader(mut self, reader: [f64; 2]) -> Self {
        self.reader = Some(reader);
        self
    }

    /// How far is far, at this zoom: the width of one tile in metres, a few of which span
    /// a screen.
    ///
    /// The one scale in the query, so that everything judging a distance -- what counts as
    /// on screen, and how fast proximity decays -- judges it against the same thing and
    /// widens together as the map zooms out.
    #[must_use]
    pub fn across(self) -> f64 {
        crate::WORLD / f64::from(1u32 << self.zoom.min(24))
    }

    /// What a reader means by naming a place: its surroundings, as a viewport centred on it.
    ///
    /// Its zoom is four past the one the map first writes the place's name at, which is
    /// where the place stops being a dot and fills about a tile: Lausanne, written at 7, is
    /// looked around at 11, some twenty kilometres; the canton of Vaud, written at 5, at 9.
    /// No deeper than 12, about ten kilometres, because a village's surroundings are the
    /// villages next to it -- the pizzeria a reader means by *near Morges* can be in
    /// Tolochenaz.
    ///
    /// These are a starting point for the query set, like the weights: `across` of this
    /// viewport is both how far the search reaches and how fast proximity decays.
    #[must_use]
    pub(crate) fn around(place: &Entry) -> Self {
        /// How many zooms past its label a place fills a tile.
        const SURROUNDINGS: u8 = 4;
        /// The narrowest surroundings a place has.
        const VILLAGE: u8 = 12;
        Self::new(
            place.point,
            place.prominence.saturating_add(SURROUNDINGS).min(VILLAGE),
        )
    }

    /// The point a search is answered from: the reader, when they are on screen, and the
    /// centre of the map otherwise.
    ///
    /// The viewport is asked two questions at once -- *where does the reader mean*, and
    /// *how wide a net* -- and only the zoom answers the second. At a city the centre
    /// answers the first as well, which is why panning to Zürich and typing finds Zürich's
    /// pizzerias. At a country it answers neither: the centre is a point in a field, and a
    /// search anchored there is answered from the field.
    ///
    /// So the reader takes the anchor whenever they are within [`across`](Self::across) of
    /// the centre, a distance that grows as the map zooms out. One rule covers the three
    /// cases a reader has: arriving anywhere and typing finds what is near *them*, panning
    /// somewhere else finds what is near *there*, and zooming out keeps them the anchor for
    /// as long as they are still on the screen.
    #[must_use]
    pub fn anchor(self) -> [f64; 2] {
        let Some(reader) = self.reader else {
            return self.centre;
        };
        let (dx, dy) = (reader[0] - self.centre[0], reader[1] - self.centre[1]);
        if dx.hypot(dy) <= self.across() {
            reader
        } else {
            self.centre
        }
    }
}

/// What a reader typed, and where they typed it.
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    /// The text as typed. It is normalized the way the names were, so the caller passes it
    /// through unchanged -- lowercasing or stripping accents first would only do the work
    /// twice.
    pub text: String,
    pub viewport: Viewport,
    /// How many answers to return.
    pub limit: usize,
    /// How the answers are ordered. These tune without rebuilding the archive, which is why
    /// they ride with the query rather than being baked into it.
    pub weights: Weights,
}

/// How many answers a typeahead shows before a reader stops reading them.
const ANSWERS: usize = 10;

impl Query {
    /// A query for `text`, seen from `viewport`.
    #[must_use]
    pub fn new(text: impl Into<String>, viewport: Viewport) -> Self {
        Self {
            text: text.into(),
            viewport,
            limit: ANSWERS,
            weights: Weights::default(),
        }
    }

    /// The same query, answered at most this many times.
    #[must_use]
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }
}

/// One answer: a thing with a name in a place, and what it scored.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    entry: Entry,
    score: f64,
}

impl Answer {
    pub(crate) fn new(entry: Entry, score: f64) -> Self {
        Self { entry, score }
    }

    /// The name to render: the canonical one of the entry, whichever spelling was typed.
    #[must_use]
    pub fn name(&self) -> &str {
        self.entry.names.first().map_or("", String::as_str)
    }

    /// Every name this entry is known by, the canonical one first.
    ///
    /// The one to render in a given language is not yet among what an entry records, so a
    /// caller that wants `Genf` rather than `Genève` picks from these itself.
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.entry.names
    }

    /// The municipality it stands in, which is what tells two `Hauptstrasse` apart.
    #[must_use]
    pub fn locality(&self) -> Option<&str> {
        self.entry.locality.as_deref()
    }

    /// Where it is, in Web Mercator metres.
    #[must_use]
    pub fn point(&self) -> [f64; 2] {
        self.entry.point
    }

    #[must_use]
    pub fn kind(&self) -> Kind {
        self.entry.kind
    }

    /// The zoom a map would first write this name at.
    ///
    /// What it is ranked by, and also what tells a country from a side street, so a caller
    /// framing the answer on a map knows how far to zoom out to hold it.
    #[must_use]
    pub fn prominence(&self) -> u8 {
        self.entry.prominence
    }

    /// The feature the tiles draw, so the map can select it or fly to it without asking
    /// anything else.
    #[must_use]
    pub fn feature(&self) -> u64 {
        self.entry.feature
    }

    /// What a reader reads about it once chosen: what it is, when it opens, how to reach it.
    #[must_use]
    pub fn details(&self) -> &Details {
        &self.entry.details
    }

    /// What it scored, which orders the answers and means nothing on its own.
    #[must_use]
    pub fn score(&self) -> f64 {
        self.score
    }
}
