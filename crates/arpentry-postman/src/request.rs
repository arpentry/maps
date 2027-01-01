//! A circuit as asked: the region, the variant, the classes of road and where to start.

use arpentry_routing::{Class, Profile};

use crate::network::Variant;
use crate::region::{Position, Region, RegionError};

/// What a reader asks of a circuit.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The roads it covers are those whose middle lies in the region.
    pub region: Region,
    pub variant: Variant,
    /// The classes of road it covers, and the only ones it walks on.
    pub classes: Vec<Class>,
    /// Where it starts and ends: at the junction nearest this position.
    pub start: Option<Position>,
}

/// What can be wrong with a circuit as asked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    #[error("a circuit needs a region: geometry, a GeoJSON polygon")]
    NoRegion,
    #[error(transparent)]
    Region(#[from] RegionError),
    #[error("{0}")]
    Variant(String),
    #[error("{0}")]
    Class(String),
    #[error("start is a longitude and a latitude in degrees: lon,lat")]
    Start,
    #[error("a circuit takes geometry, variant, classes and start, not {0}")]
    Unknown(String),
}

impl Request {
    /// A request from the pairs of a query string: `geometry`, a `GeoJSON` `Polygon` or
    /// `MultiPolygon` in degrees; `variant`, `directed` (the default) or `undirected`;
    /// `classes`, the names of the classes of road separated by commas, by default every
    /// class `profile` takes; and `start`, `lon,lat`. Classes the profile does not take are
    /// dropped: no road of theirs is in its archive.
    ///
    /// # Errors
    ///
    /// If a parameter is missing, malformed or not one of those.
    pub fn parse<K: AsRef<str>, V: AsRef<str>>(
        pairs: impl IntoIterator<Item = (K, V)>,
        profile: Profile,
    ) -> Result<Self, RequestError> {
        let (mut region, mut variant, mut classes, mut start) = (None, None, None, None);
        for (key, value) in pairs {
            let value = value.as_ref();
            match key.as_ref() {
                "geometry" => region = Some(Region::from_geojson(value)?),
                "variant" => variant = Some(value.parse().map_err(RequestError::Variant)?),
                "classes" => {
                    let named = value
                        .split(',')
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::parse)
                        .collect::<Result<Vec<Class>, String>>()
                        .map_err(RequestError::Class)?;
                    classes = Some(named);
                }
                "start" => start = Some(position(value).ok_or(RequestError::Start)?),
                // The key a map is let in by is the gate's, not the circuit's.
                "key" => {}
                other => return Err(RequestError::Unknown(other.to_owned())),
            }
        }
        let taken = profile.classes();
        let mut classes = classes.unwrap_or_else(|| taken.clone());
        classes.retain(|class| taken.contains(class));
        classes.sort_unstable();
        classes.dedup();
        Ok(Request {
            region: region.ok_or(RequestError::NoRegion)?,
            variant: variant.unwrap_or_default(),
            classes,
            start,
        })
    }
}

/// `lon,lat` in degrees.
fn position(text: &str) -> Option<Position> {
    let (lon, lat) = text.split_once(',')?;
    let (lon, lat): (f64, f64) = (lon.trim().parse().ok()?, lat.trim().parse().ok()?);
    ((-180.0..=180.0).contains(&lon) && (-90.0..=90.0).contains(&lat)).then_some([lon, lat])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: &str =
        r#"{"type":"Polygon","coordinates":[[[6.6,46.5],[6.7,46.5],[6.7,46.6],[6.6,46.5]]]}"#;

    #[test]
    fn a_request_takes_its_defaults_from_the_profile() {
        let request = Request::parse([("geometry", SQUARE)], Profile::Car).unwrap();
        assert_eq!(request.variant, Variant::Directed);
        assert_eq!(request.classes, Profile::Car.classes());
        assert_eq!(request.start, None);
    }

    #[test]
    fn classes_a_profile_does_not_take_are_dropped() {
        let request = Request::parse(
            [
                ("geometry", SQUARE),
                ("variant", "undirected"),
                ("classes", "path,local,motorway,local"),
                ("start", "6.65,46.55"),
            ],
            Profile::Foot,
        )
        .unwrap();
        assert_eq!(request.variant, Variant::Undirected);
        assert_eq!(request.classes, [Class::Local, Class::Path]);
        assert_eq!(request.start, Some([6.65, 46.55]));
    }

    #[test]
    fn a_malformed_request_says_what_is_wrong() {
        let refused = |pairs: &[(&str, &str)]| {
            Request::parse(pairs.iter().copied(), Profile::Car).unwrap_err()
        };
        assert_eq!(refused(&[]), RequestError::NoRegion);
        assert!(matches!(
            refused(&[("geometry", SQUARE), ("variant", "mixed")]),
            RequestError::Variant(_)
        ));
        assert!(matches!(
            refused(&[("geometry", SQUARE), ("classes", "lane")]),
            RequestError::Class(_)
        ));
        assert_eq!(
            refused(&[("geometry", SQUARE), ("start", "here")]),
            RequestError::Start
        );
        assert_eq!(
            refused(&[("geometry", SQUARE), ("bbox", "0,0,1,1")]),
            RequestError::Unknown("bbox".into())
        );
    }
}
