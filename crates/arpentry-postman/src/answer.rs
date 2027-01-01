//! A circuit as `GeoJSON`: one line, walked in order, and what it costs.

use serde_json::{Value, json};

use crate::network::Road;
use crate::solve::Circuit;

/// The circuit as a `GeoJSON` `Feature` whose geometry is the line walked, each position with
/// its elevation where known.
///
/// Its properties count time in milliseconds and lengths in metres:
///
/// - `variant`;
/// - `time`, `distance`, `ascent` and `descent`, all of the circuit;
/// - `roads`: how many required roads it covers;
/// - `service`: the `time` and `distance` covering them;
/// - `deadhead`: the same between them, and the `ranges` of the line's positions, `[first,
///   last]`, walked so;
/// - `against`: how many roads it walks against their one-way direction, which only the
///   undirected variant does;
/// - `left_out`: how many required roads it cannot reach, and their `distance`;
/// - `bound`: no circuit over the same roads walks less between them; see
///   [`Circuit::bound`].
#[must_use]
pub fn feature(roads: &[Road], circuit: &Circuit) -> Value {
    let mut coordinates: Vec<Value> = Vec::new();
    let mut last: Option<[f64; 2]> = None;
    let mut heights: Vec<f64> = Vec::new();
    let (mut service_time, mut service_distance) = (0u64, 0.0f64);
    let (mut deadhead_time, mut deadhead_distance) = (0u64, 0.0f64);
    let mut ranges: Vec<[usize; 2]> = Vec::new();
    let mut against = 0;
    for step in &circuit.steps {
        let road = &roads[step.road as usize];
        let time = u64::from(road.time(step.forward));
        if step.service {
            service_time += time;
            service_distance += road.length;
        } else {
            deadhead_time += time;
            deadhead_distance += road.length;
        }
        if !road.allows(step.forward) {
            against += 1;
        }
        let points: Vec<([f64; 2], f32)> = if step.forward {
            road.shape
                .iter()
                .copied()
                .zip(road.heights.iter().copied())
                .collect()
        } else {
            road.shape
                .iter()
                .copied()
                .zip(road.heights.iter().copied())
                .rev()
                .collect()
        };
        let first = coordinates.len().saturating_sub(1);
        for (position, height) in points {
            if last == Some(position) {
                continue;
            }
            last = Some(position);
            if height.is_nan() {
                coordinates.push(json!(position));
            } else {
                heights.push(f64::from(height));
                coordinates.push(json!([
                    position[0],
                    position[1],
                    (f64::from(height) * 10.0).round() / 10.0
                ]));
            }
        }
        if !step.service {
            let end = coordinates.len() - 1;
            match ranges.last_mut() {
                Some(range) if range[1] == first => range[1] = end,
                _ => ranges.push([first, end]),
            }
        }
    }
    let (mut ascent, mut descent) = (0.0, 0.0);
    for pair in heights.windows(2) {
        let rise = pair[1] - pair[0];
        if rise > 0.0 {
            ascent += rise;
        } else {
            descent -= rise;
        }
    }
    let left_distance: f64 = circuit
        .left_out
        .iter()
        .map(|&road| roads[road as usize].length)
        .sum();
    let round = |metres: f64| metres.round();
    let properties = json!({
        "variant": circuit.variant.name(),
        "time": service_time + deadhead_time,
        "distance": round(service_distance + deadhead_distance),
        "ascent": round(ascent),
        "descent": round(descent),
        "roads": roads.iter().filter(|road| road.required).count() - circuit.left_out.len(),
        "service": { "time": service_time, "distance": round(service_distance) },
        "deadhead": {
            "time": deadhead_time,
            "distance": round(deadhead_distance),
            "ranges": ranges,
        },
        "against": against,
        "left_out": { "count": circuit.left_out.len(), "distance": round(left_distance) },
        "bound": circuit.bound,
    });
    json!({
        "type": "Feature",
        "properties": properties,
        "geometry": { "type": "LineString", "coordinates": coordinates },
    })
}
