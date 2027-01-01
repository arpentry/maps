//! A theme repaints the basemap, and nothing else.
//!
//! A theme is a module in `map/themes/`, chosen by `ARPENTRY_THEME` when the map is
//! evaluated. Every layer reads its colours from the theme, so nothing stops a theme -- or a
//! layer reading one -- from changing what the map draws rather than how it looks: a width,
//! a filter, a zoom. The site offers the themes as palettes of one map, and a reader who
//! switches palette expects the same map back. That is what this asserts, once for every
//! theme, against the map drawn without one.

use std::fs;
use std::path::{Path, PathBuf};

use arpentry_maplibre::map::MapSpec;
use serde_json::Value;

#[test]
fn every_theme_repaints_and_changes_nothing_else() {
    let plain = evaluate(None);
    for theme in themes() {
        let themed = evaluate(Some(&theme));
        // A theme may repaint nothing: `day` is the one the map is drawn in when none is named.
        compare(&plain, &themed, "", &mut 0)
            .unwrap_or_else(|difference| panic!("the theme {theme} {difference}"));
        MapSpec::parse(&themed.to_string())
            .unwrap_or_else(|error| panic!("the theme {theme} is not a map: {error}"));
    }
}

#[test]
fn a_theme_reaches_the_modules() {
    let mut repainted = 0;
    compare(&evaluate(None), &evaluate(Some("dark")), "", &mut repainted).unwrap();
    assert!(
        repainted > 100,
        "the dark theme repaints {repainted} colours"
    );
}

/// What `theme.js` gives a written-out palette from `openstreetmap`: the colour of what the
/// reader has chosen, the same whoever reads the map.
const SHARED: [&str; 2] = ["selectionColor", "selectionInkColor"];

/// The palettes drawn for a reader with a colour vision deficiency are written out, and are what
/// `palettes.js` makes of `openstreetmap`. A colour one left out was drawn in `openstreetmap`'s,
/// which no reader of that palette was given: the main roads below zoom 6 were pink and orange on
/// the grey map drawn for a reader who sees no hue, and turned grey at 6.
#[test]
fn a_written_out_palette_is_the_one_made_from_openstreetmap() {
    let object = |module: &str| -> serde_json::Map<String, Value> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("map")
            .join(module);
        let evaluation = arpentry_script::evaluate(&path, [])
            .unwrap_or_else(|error| panic!("{module}: {error}"));
        serde_json::from_str(&evaluation.json).unwrap()
    };
    let made = object("palettes.js");
    assert_eq!(made.len(), 8);
    for (name, mut palette) in made {
        let palette = palette.as_object_mut().unwrap();
        palette.retain(|key, _| !SHARED.contains(&key.as_str()));
        let written = object(&format!("themes/{name}.js"));
        for (key, colour) in &*palette {
            assert_eq!(written.get(key), Some(colour), "{key} of {name}");
        }
        assert_eq!(
            written.len(),
            palette.len(),
            "{name} states a key of its own"
        );
    }
}

#[test]
fn an_unknown_theme_is_refused() {
    let error = arpentry_script::evaluate(&entry(), [env("no-such-theme")]).unwrap_err();
    assert!(error.to_string().contains("no-such-theme"), "{error}");
}

/// The map, drawn in a theme or in none.
fn evaluate(theme: Option<&str>) -> Value {
    let evaluation = arpentry_script::evaluate(&entry(), theme.map(env))
        .unwrap_or_else(|error| panic!("{theme:?}: {error}"));
    serde_json::from_str(&evaluation.json).unwrap()
}

fn entry() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("map/map.js")
}

fn env(theme: &str) -> (String, String) {
    ("ARPENTRY_THEME".to_owned(), theme.to_owned())
}

/// The themes, which is whatever the directory holds: `theme.js` offers one per module
/// there, so a module added is a theme offered.
fn themes() -> Vec<String> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("map/themes");
    let mut names: Vec<String> = fs::read_dir(directory)
        .expect("the themes are committed beside the map")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "js"))
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert!(names.len() > 1, "no theme is committed");
    names
}

/// Walks two documents side by side, counting the colours one repaints in the other, and
/// answers where they first differ in any other way.
fn compare(plain: &Value, themed: &Value, at: &str, repainted: &mut usize) -> Result<(), String> {
    let differ = || Err(format!("turns {at} from {plain} into {themed}"));
    match (plain, themed) {
        (Value::Array(plain), Value::Array(themed)) => {
            if plain.len() != themed.len() {
                return differ();
            }
            for (index, (plain, themed)) in plain.iter().zip(themed).enumerate() {
                compare(plain, themed, &format!("{at}/{index}"), repainted)?;
            }
            Ok(())
        }
        (Value::Object(plain), Value::Object(themed)) => {
            if plain.len() != themed.len() {
                return differ();
            }
            for (key, plain) in plain {
                let Some(themed) = themed.get(key) else {
                    return differ();
                };
                compare(plain, themed, &format!("{at}/{key}"), repainted)?;
            }
            Ok(())
        }
        _ if plain == themed => Ok(()),
        _ if is_colour(plain) && is_colour(themed) => {
            *repainted += 1;
            Ok(())
        }
        _ => differ(),
    }
}

/// A colour as the themes write them: `rgb(…)`, `rgba(…)` or `#rrggbb`.
fn is_colour(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| text.starts_with('#') || text.starts_with("rgb"))
}
