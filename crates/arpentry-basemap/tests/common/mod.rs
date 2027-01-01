//! What the tests that derive the basemap's recipes over a small import share.

use std::path::Path;

use arpentry_basemap::{
    CANOPY_HEIGHT, ICESHEET_POLYGONS, SIMPLIFIED_WATER_POLYGONS, WATER_POLYGONS,
};
use arpentry_collection::{CollectionWriter, Feature};

/// Every collection the recipes of either flavor read that no recipe writes: the three of the
/// OpenStreetMap import, the three of Overture's, and the ones imported beside them. The derive asks to find them all, whichever
/// collections it is asked to build, so a recipe that reads a new one adds it here and in no
/// test.
const IMPORTED: [&str; 10] = [
    arpentry_import::POINTS,
    arpentry_import::LINES,
    arpentry_import::AREAS,
    arpentry_import::OVERTURE_POINTS,
    arpentry_import::OVERTURE_LINES,
    arpentry_import::OVERTURE_AREAS,
    WATER_POLYGONS,
    SIMPLIFIED_WATER_POLYGONS,
    ICESHEET_POLYGONS,
    CANOPY_HEIGHT,
];

/// Writes a collection of these features, each under its identifier.
pub(crate) fn write(data: &Path, name: &str, features: &[(u64, Feature)]) {
    let mut writer = CollectionWriter::create(&data.join(name)).expect("a writer");
    for (id, feature) in features {
        writer.add(*id, feature).expect("added");
    }
    writer.finish(None).expect("finished");
}

/// Writes, empty, every imported collection the test has not written: what the recipes read
/// and the test is not about.
pub(crate) fn rest(data: &Path) {
    for name in IMPORTED {
        if !data.join(name).exists() {
            write(data, name, &[]);
        }
    }
}
