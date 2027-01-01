//! What the gazetteer holds: one thing with a name in a place.

use crate::details::Details;

/// One thing with a name in a place: not one feature.
///
/// OpenStreetMap stores a street as the segments its topology gives it, so a name that a
/// reader means once arrives several thousand times. Whoever builds the gazetteer collapses
/// those into one entry before handing it over; this type is what survives that collapse.
///
/// Every name in [`names`](Self::names) keys the same entry, so `Geneva`, `Genève`, `Genf`
/// and `Ginevra` find one place. The first is the one an answer is rendered with.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Every name the entry is found by, the canonical one first. Names that normalize to
    /// the same key are one key; an entry with no name is not an entry.
    pub names: Vec<String>,
    /// Where the entry is, in Web Mercator metres: the label point, not the geometry.
    pub point: [f64; 2],
    /// What the entry is, which ranking reads as a weak prior.
    pub kind: Kind,
    /// How much the name matters, as the zoom the map first writes it at: 0 is a
    /// continent and 16 a side street. It decides which tier holds the entry and the order
    /// its postings run in, so it is settled at build time and never recomputed.
    pub prominence: u8,
    /// The municipality the entry stands in, which is what makes an answer read
    /// *Hauptstrasse, Wädenswil*.
    pub locality: Option<String>,
    /// The identifier of the feature the tiles draw, so a result can be selected, outlined
    /// or flown to without a second lookup.
    pub feature: u64,
    /// What a reader reads about the entry once they have chosen it: what it is, when it
    /// opens, how to reach it. Carried and never searched.
    pub details: Details,
}

/// The least prominent place a reader can name as *where* from anywhere: a village.
///
/// Past it lie the hamlets and the named spots, which are nine in ten of the places --
/// 67,730 of 74,616 in Switzerland -- and which nobody far away names as where they mean.
/// Near the reader they are still found, in the shards the reader's own search reads.
const PLACE_HORIZON: u8 = 13;

impl Entry {
    /// Whether a reader anywhere can name this as where they mean: a settlement or a
    /// boundary, a village or larger.
    #[must_use]
    pub fn is_place(&self) -> bool {
        is_place(self.kind, self.prominence)
    }

    /// What tells this entry from every other one, whichever shard it was read out of.
    ///
    /// A place is written twice, once in space and once by name, and a query reads both;
    /// this is what lets it answer with the place once. The feature alone would do for an
    /// archive built from OpenStreetMap, where one feature makes one entry, but not for
    /// whatever else a caller builds from, so the point and the name it renders with come
    /// along.
    pub(crate) fn identity(&self) -> (u64, [u64; 2], &str) {
        (
            self.feature,
            [self.point[0].to_bits(), self.point[1].to_bits()],
            self.names.first().map_or("", String::as_str),
        )
    }
}

/// What an entry is.
///
/// Six kinds, because they are the six the corpus separates into and because ranking wants
/// a prior: asked for a bare name, a reader more often means the village than the bus stop
/// named after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Kind {
    /// A settlement: a country, a city, a village, a quarter.
    Place = 0,
    /// A street, a square, or anything else a road network names.
    Street = 1,
    /// A peak, a lake, a glacier, a forest.
    Natural = 2,
    /// A point of interest: a shop, a school, a station, a restaurant.
    Poi = 3,
    /// A boundary: a canton, a district, a municipality as an area rather than a point.
    Administrative = 4,
    /// Everything else that carries a name.
    Other = 5,
}

/// Whether a reader could name an entry of this kind and prominence as where they mean: a
/// settlement or a boundary, a village or larger. These are what the places index holds.
pub(crate) fn is_place(kind: Kind, prominence: u8) -> bool {
    matches!(kind, Kind::Place | Kind::Administrative) && prominence <= PLACE_HORIZON
}

impl Kind {
    /// The kinds, in the order their discriminants run, so that a stored byte is read back
    /// by indexing rather than by a match nobody keeps in step.
    const ALL: [Self; 6] = [
        Self::Place,
        Self::Street,
        Self::Natural,
        Self::Poi,
        Self::Administrative,
        Self::Other,
    ];

    /// What the kind is called, in an answer and in a collection.
    ///
    /// A name of its own rather than the `Debug` spelling, because this one is a wire
    /// format: it is written into the `places` collection and read back out of it, and
    /// into every answer a Worker serves. Renaming a variant should not silently rename it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Place => "place",
            Self::Street => "street",
            Self::Natural => "natural",
            Self::Poi => "poi",
            Self::Administrative => "administrative",
            Self::Other => "other",
        }
    }

    /// The kind that name means, or [`Kind::Other`] for one this version does not know.
    #[must_use]
    pub fn named(name: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|kind| kind.name() == name)
            .unwrap_or(Self::Other)
    }

    /// The kind a stored byte names, or [`Kind::Other`] for a byte from a later version
    /// that named a kind this one does not know.
    ///
    /// Reading an unknown kind as `Other` rather than as an error keeps a shard readable:
    /// the entry is still a name in a place, and only its prior is lost.
    pub(crate) fn from_byte(byte: u8) -> Self {
        Self::ALL.get(byte as usize).copied().unwrap_or(Self::Other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_survives_its_byte() {
        for kind in Kind::ALL {
            assert_eq!(Kind::from_byte(kind as u8), kind);
        }
    }

    #[test]
    fn a_kind_from_a_later_version_is_read_as_other() {
        assert_eq!(Kind::from_byte(200), Kind::Other);
        assert_eq!(Kind::named("something later"), Kind::Other);
    }

    #[test]
    fn a_kind_survives_its_name() {
        for kind in Kind::ALL {
            assert_eq!(Kind::named(kind.name()), kind);
        }
    }
}
