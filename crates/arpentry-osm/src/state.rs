//! The state files of an OpenStreetMap replication server.
//!
//! A replication server publishes one state per sequence number, and the files that carry
//! the changes between them under a path derived from that number. This module parses a
//! state file, builds those paths, and locates the state that precedes a timestamp.
//!
//! Fetching is left to the caller: [`latest_before`] takes a probe, so the search runs the
//! same way over a server, a mirror, or a directory of files, and can be exercised without
//! any of them.

use std::str::FromStr;

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::error::{Error, Format, Result};
use crate::model::State;

impl FromStr for State {
    type Err = Error;

    /// Parses a state file, a list of `key=value` lines.
    fn from_str(text: &str) -> Result<State> {
        let mut sequence_number = None;
        let mut timestamp = None;
        for line in text.lines() {
            // The value of a timestamp holds colons, so only the first separator delimits
            // the key.
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "sequenceNumber" => sequence_number = value.trim().parse().ok(),
                // State files escape the colons of a timestamp with backslashes.
                "timestamp" => {
                    timestamp = OffsetDateTime::parse(&value.replace('\\', ""), &Rfc3339).ok();
                }
                _ => {}
            }
        }
        match (sequence_number, timestamp) {
            (Some(sequence_number), Some(timestamp)) => Ok(State {
                sequence_number,
                timestamp,
            }),
            (None, _) => Err(Error::malformed(Format::State, "no sequence number")),
            (_, None) => Err(Error::malformed(Format::State, "no timestamp")),
        }
    }
}

/// Returns the URL of a replication file.
///
/// Sequence numbers are zero-padded to nine digits and split into three directory levels, so
/// 1234 becomes `000/001/234`; `extension` selects the file at that path, e.g. `state.txt`
/// or `osc.gz`.
///
/// ```
/// # use arpentry_osm::state::replication_url;
/// assert_eq!(
///     replication_url("https://planet.osm.org/replication/hour", 1234, "state.txt"),
///     "https://planet.osm.org/replication/hour/000/001/234.state.txt",
/// );
/// ```
#[must_use]
pub fn replication_url(base: &str, sequence_number: u64, extension: &str) -> String {
    let digits = format!("{sequence_number:09}");
    let (high, rest) = digits.split_at(digits.len() - 6);
    let (middle, low) = rest.split_at(3);
    format!(
        "{}/{high}/{middle}/{low}.{extension}",
        base.trim_end_matches('/')
    )
}

/// How many sequence numbers in a row are asked for before a stretch is taken to be empty.
const STRETCH: u64 = 8;

/// Finds the most recent state whose timestamp precedes `timestamp`.
///
/// `probe` returns the state with a sequence number, or `None` when it cannot be read, which
/// is no failure: a server drops its old states, and may drop some between others. An answer
/// that carries another sequence number is taken for a missing one.
///
/// Where no state left precedes `timestamp`, the answer is the oldest one found, `latest` at
/// worst. Where fewer than one state in eight is left, a more recent one than the answer may
/// have gone unseen; the changes since the answer still cover all those since `timestamp`.
///
/// What is asked for is usually recent, and what is recent is what a server keeps, so the
/// search strides back from the latest state, twice as far each time, until it lands on one
/// that precedes `timestamp`, and then halves what lies between.
pub fn latest_before(
    timestamp: OffsetDateTime,
    latest: State,
    mut probe: impl FnMut(u64) -> Option<State>,
) -> State {
    if latest.timestamp < timestamp {
        return latest;
    }
    // The answer, unless it is `found` already, is in `floor..after.sequence_number`.
    let mut found = None;
    let mut floor = 0;
    let mut after = latest;
    let mut stride = Some(1u64);
    while floor < after.sequence_number {
        let width = after.sequence_number - floor;
        let asked = match stride {
            Some(stride) => after.sequence_number - stride.min(width),
            None => floor + width / 2,
        };
        let stretch = floor.max(asked.saturating_sub(STRETCH - 1))..=asked;
        let state = stretch
            .rev()
            .find_map(|number| probe(number).filter(|state| state.sequence_number == number));
        match state {
            Some(state) if state.timestamp < timestamp => {
                floor = state.sequence_number + 1;
                found = Some(state);
                stride = None;
            }
            Some(state) => {
                after = state;
                stride = stride.map(|stride| stride.saturating_mul(2));
            }
            // An empty stretch on the way back is strode over; one between is given up, and
            // what is under it with it.
            None => match stride {
                Some(back) if back < width => stride = Some(back.saturating_mul(2)),
                Some(_) => stride = None,
                None => floor = asked + 1,
            },
        }
    }
    found.unwrap_or(after)
}
