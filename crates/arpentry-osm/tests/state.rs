//! The replication state file and the search over a server's states.
//!
//! The search runs against a stand-in server rather than the network, which is what makes the
//! pruned cases testable.

use std::cell::RefCell;
use std::collections::HashSet;

use arpentry_osm::State;
use arpentry_osm::state::{latest_before, replication_url};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

#[test]
fn reads_a_state_file() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/state.txt");
    let text = std::fs::read_to_string(path).expect("the fixture is checked in");
    let state: State = text.parse().expect("the fixture is a state file");
    assert_eq!(state.sequence_number, 1);
    assert_eq!(state.timestamp, datetime!(2000-01-01 00:00:00 UTC));
}

#[test]
fn reports_a_state_file_that_is_missing_a_field() {
    assert!("sequenceNumber=1".parse::<State>().is_err());
    assert!(
        "timestamp=2000-01-01T00\\:00\\:00Z"
            .parse::<State>()
            .is_err()
    );
}

#[test]
fn builds_the_url_of_a_replication_file() {
    let base = "https://planet.osm.org/replication/hour";
    assert_eq!(
        replication_url(base, 1234, "state.txt"),
        "https://planet.osm.org/replication/hour/000/001/234.state.txt"
    );
    assert_eq!(
        replication_url(base, 0, "osc.gz"),
        "https://planet.osm.org/replication/hour/000/000/000.osc.gz"
    );
    assert_eq!(
        replication_url(base, 987_654_321, "osc.gz"),
        "https://planet.osm.org/replication/hour/987/654/321.osc.gz"
    );
    // A trailing slash on the base does not double up.
    assert_eq!(
        replication_url("https://example.org/", 1, "state.txt"),
        "https://example.org/000/000/001.state.txt"
    );
}

const EPOCH: OffsetDateTime = datetime!(2020-01-01 00:00:00 UTC);

/// A server publishing one state per hour, of which only some sequence numbers survive.
struct Server {
    latest_id: u64,
    published: fn(u64) -> bool,
    probed: RefCell<HashSet<u64>>,
}

impl Server {
    fn new(latest_id: u64, published: fn(u64) -> bool) -> Self {
        Server {
            latest_id,
            published,
            probed: RefCell::new(HashSet::new()),
        }
    }

    fn probe(&self, sequence_number: u64) -> Option<State> {
        self.probed.borrow_mut().insert(sequence_number);
        if sequence_number > self.latest_id || !(self.published)(sequence_number) {
            return None;
        }
        Some(state(sequence_number))
    }

    fn latest(&self) -> State {
        state(self.latest_id)
    }
}

fn state(sequence_number: u64) -> State {
    State {
        sequence_number,
        timestamp: timestamp_of(sequence_number),
    }
}

fn timestamp_of(sequence_number: u64) -> OffsetDateTime {
    EPOCH + Duration::hours(i64::try_from(sequence_number).unwrap())
}

#[test]
fn returns_the_latest_state_when_the_timestamp_is_in_the_future() {
    let server = Server::new(1000, |_| true);
    let found = latest_before(timestamp_of(5000), server.latest(), |id| server.probe(id));
    assert_eq!(found.sequence_number, 1000);
}

#[test]
fn returns_the_latest_state_when_the_server_has_a_single_state() {
    let server = Server::new(0, |_| true);
    let found = latest_before(EPOCH - Duration::hours(10), server.latest(), |id| {
        server.probe(id)
    });
    assert_eq!(found.sequence_number, 0);
}

#[test]
fn finds_the_state_before_a_timestamp_on_a_complete_sequence() {
    let server = Server::new(1000, |_| true);
    for target in [1u64, 2, 137, 500, 999] {
        // A timestamp halfway through an hour must resolve to the state that opened it.
        let when = timestamp_of(target) + Duration::minutes(30);
        let found = latest_before(when, server.latest(), |id| server.probe(id));
        assert_eq!(found.sequence_number, target, "target {target}");
    }
}

#[test]
fn finds_the_state_before_a_timestamp_when_states_are_pruned() {
    // Only every seventh state survives, so most probes come back empty.
    let server = Server::new(1000, |id| id % 7 == 0);
    let found = latest_before(timestamp_of(500), server.latest(), |id| server.probe(id));
    assert!(found.timestamp < timestamp_of(500));
    // The answer is the newest surviving state before the timestamp, 497 = 71 * 7.
    assert_eq!(found.sequence_number, 497);
}

/// A server that keeps only its recent states, as most do.
#[test]
fn answers_the_oldest_state_left_when_none_precedes_the_timestamp() {
    let server = Server::new(6_000_000, |id| id >= 5_900_000);
    let found = latest_before(timestamp_of(40), server.latest(), |id| server.probe(id));
    assert_eq!(found.sequence_number, 5_900_000);
    let asked = server.probed.borrow().len();
    assert!(asked < 400, "probes: {asked}");

    let found = latest_before(timestamp_of(5_900_001), server.latest(), |id| {
        server.probe(id)
    });
    assert_eq!(found.sequence_number, 5_900_000);
}

/// Every timestamp, against the answer a walk over all the states gives.
#[test]
fn agrees_with_a_walk_whatever_is_missing() {
    for published in [
        (|_| true) as fn(u64) -> bool,
        |id| id % 3 == 1,
        |id| id > 40 && id % 5 != 0,
    ] {
        let server = Server::new(200, published);
        let kept: Vec<u64> = (0..200).filter(|&id| published(id)).chain([200]).collect();
        for target in 0..=201 {
            let expected = kept
                .iter()
                .rev()
                .find(|&&id| id < target)
                .unwrap_or(&kept[0]);
            let found = latest_before(timestamp_of(target), server.latest(), |id| server.probe(id));
            assert_eq!(found.sequence_number, *expected, "before {target}");
        }
    }
}

#[test]
fn searches_a_thousand_states_in_a_handful_of_probes() {
    let server = Server::new(1000, |_| true);
    let found = latest_before(timestamp_of(500), server.latest(), |id| server.probe(id));
    // The search is strict: asked for the state before the instant state 500 was cut, it
    // answers 499 rather than 500 itself.
    assert_eq!(found.sequence_number, 499);
    // A linear walk would have cost 500.
    assert!(
        server.probed.borrow().len() < 32,
        "probes: {}",
        server.probed.borrow().len()
    );
}

/// A server whose missing files redirect to one that is there. The search ends, where one
/// that followed the answer would be handed the same state for ever.
#[test]
fn an_answer_that_is_another_state_is_no_answer() {
    for (latest_id, answered, expected) in [
        (1000, 1000, 1000),
        (1000, 500, 500),
        (u64::MAX, u64::MAX, u64::MAX),
    ] {
        let latest = State {
            sequence_number: latest_id,
            timestamp: EPOCH,
        };
        let answer = State {
            sequence_number: answered,
            timestamp: EPOCH - Duration::hours(2),
        };
        let mut probes = 0;
        let found = latest_before(EPOCH - Duration::hours(1), latest, |_| {
            probes += 1;
            assert!(probes < 2000, "the search does not end");
            Some(answer)
        });
        assert_eq!(found.sequence_number, expected);
    }
}
