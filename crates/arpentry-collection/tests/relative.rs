//! A collection named by a bare name, with no directory before it, is published in the
//! current directory. Apart from the other tests because the current directory is the
//! process's, not a test's.

use std::path::Path;

use arpentry_collection::{Collection, CollectionWriter, Feature};
use geo::point;

#[test]
fn a_bare_name_is_a_collection_of_the_current_directory() {
    let directory = tempfile::tempdir().unwrap();
    std::env::set_current_dir(directory.path()).unwrap();
    let write = |count: u64| {
        let mut writer = CollectionWriter::create(Path::new("cities")).unwrap();
        for id in 0..count {
            let city = Feature::new(point!(x: 0.0, y: 0.0).into());
            writer.add(id, &city).unwrap();
        }
        writer.finish(None)
    };

    for count in [1, 2] {
        write(count).unwrap();
        let cities = Collection::open(Path::new("cities")).unwrap();
        assert_eq!(cities.len() as u64, count);
    }
    // The name and the generation it points at: the one it replaced is gone.
    assert_eq!(std::fs::read_dir(".").unwrap().count(), 2);
}
