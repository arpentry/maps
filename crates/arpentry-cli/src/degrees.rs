//! Areas given on the command line, in degrees.

use arpentry_collection::{Rect, mercator};

/// Parses west,south,east,north in degrees into the rectangle they cover in metres.
/// A box that runs backwards is refused rather than swapped, and so is one that is not of
/// finite numbers: `nan` parses, and compares as neither.
pub(crate) fn parse_bbox(text: &str) -> Result<Rect, String> {
    let values: Vec<f64> = text
        .split(',')
        .map(|value| {
            value
                .trim()
                .parse()
                .map_err(|error| format!("{value:?} is not a number: {error}"))
        })
        .collect::<Result<_, _>>()?;
    let [west, south, east, north] = values[..] else {
        return Err("a bounding box is four numbers: west,south,east,north".to_owned());
    };
    if !values.iter().all(|value| value.is_finite()) {
        return Err("a bounding box is in degrees, and finite".to_owned());
    }
    if west > east || south > north {
        return Err("a bounding box runs west to east and south to north".to_owned());
    }
    Ok(Rect::new(
        mercator::from_degrees(west, south),
        mercator::from_degrees(east, north),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_box() {
        let area = parse_bbox("5.9559,45.8180,10.4921,47.8084").unwrap();
        assert!(area.min[0] < area.max[0] && area.min[1] < area.max[1]);
        assert!(parse_bbox("1,2,3").is_err());
        assert!(parse_bbox("3,2,1,4").is_err());
        assert!(parse_bbox("1,2,x,4").is_err());
        // Numbers to a parser, and nowhere on the ground.
        assert!(parse_bbox("nan,nan,nan,nan").is_err());
        assert!(parse_bbox("-inf,45,inf,47").is_err());
    }
}
