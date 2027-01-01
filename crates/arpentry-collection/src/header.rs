//! `header.json`: what a collection says about itself, in plain text.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

/// What a collection says about itself, written beside its features as `header.json`.
///
/// It is written for people as much as for programs: `arpentry info` prints it, and its
/// bounds are in degrees for that reason. Two members carry weight beyond description. The
/// **generation** is different for every collection ever written, even two with the same
/// content, which is how a recipe tells that an input changed. The **provenance** records
/// what wrote the collection and which generation of each input it read; it is absent from
/// an imported collection.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    pub count: u64,
    /// West, south, east, north in degrees; absent from an empty collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f64; 4]>,
    /// The smallest zoom range holding every feature's, as `[min, end)`; absent from an
    /// empty collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zooms: Option<[u8; 2]>,
    /// Every tag key a feature carries, sorted.
    pub keys: Vec<String>,
    /// The kinds of geometry the features have, sorted.
    pub geometry: Vec<String>,
    pub generation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Provenance>,
}

/// What wrote a collection, and from what.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Provenance {
    /// The recipe, which is also the name of the collection it writes.
    pub recipe: String,
    /// The version of the recipe that ran.
    pub version: String,
    /// The generation of each input it read, by name.
    pub inputs: BTreeMap<String, String>,
}

/// A generation no other collection has had: sixteen hex digits, from the clock, the
/// process and a counter, mixed by a hasher keyed at random when the process started.
pub(crate) fn generation() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    hasher.write_u128(now.as_nanos());
    hasher.write_u32(std::process::id());
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generations_differ() {
        let first = generation();
        assert_eq!(first.len(), 16);
        assert_ne!(first, generation());
    }

    #[test]
    fn reads_the_documented_header() {
        let header: Header = serde_json::from_str(
            r#"{"name":"landuse.z9","count":412803,"bounds":[5.95,45.81,10.49,47.81],
                "zooms":[9,10],"keys":["landuse"],"geometry":["MultiPolygon","Polygon"],
                "generation":"3f9c0a2e5b714d18",
                "provenance":{"recipe":"landuse.z9","version":"a41c7e02",
                              "inputs":{"landuse.z10":"77d2e91c04ab3f65"}}}"#,
        )
        .unwrap();
        assert_eq!(header.zooms, Some([9, 10]));
        assert_eq!(
            header.provenance.unwrap().inputs["landuse.z10"],
            "77d2e91c04ab3f65"
        );
    }
}
