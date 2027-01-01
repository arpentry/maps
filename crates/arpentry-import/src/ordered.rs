//! Work done on every core and gathered in order.

use std::collections::BTreeMap;
use std::num::NonZero;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::thread;

use crate::ImportError;

/// The stack of a thread that produces: the main thread's, which is where this work ran
/// before it was spread, and what the repair of the largest areas was written against.
const STACK: usize = 8 << 20;

/// Runs `produce` on each of `items` on a thread per core, each thread with the state
/// `init` made for it, and hands what it returns to `consume` on this thread, in the order
/// of `items`: what is written is what one thread would have written. An item `produce`
/// returns nothing for is passed over.
///
/// Items are taken in order and finish nearly in order, so the few that finish early are
/// held until the ones before them arrive. The first error, from either side, stops both.
///
/// The threads are this function's own, not a pool's. What is produced may itself spread
/// work over the pool -- the union behind an area's repair does, for a large one -- and a
/// pool's thread waits for such work by taking whatever else is queued, here another item,
/// inside the one it has: over a planet's worth of items the nesting outgrew the stack. A
/// thread of its own just waits.
pub(crate) fn ordered<I: Send, S, T: Send>(
    items: impl Iterator<Item = I> + Send,
    init: impl Fn() -> S + Sync,
    produce: impl Fn(&mut S, I) -> Result<Option<T>, ImportError> + Sync,
    mut consume: impl FnMut(T) -> Result<(), ImportError>,
) -> Result<(), ImportError> {
    type Message<T> = (usize, Result<Option<T>, ImportError>);
    let threads = thread::available_parallelism().map_or(1, NonZero::get);
    let (sender, receiver) = mpsc::sync_channel::<Message<T>>(threads * 2);
    let items = Mutex::new(items.enumerate());
    let failed = AtomicBool::new(false);
    thread::scope(|scope| {
        for _ in 0..threads {
            let sender = sender.clone();
            let (items, failed, init, produce) = (&items, &failed, &init, &produce);
            thread::Builder::new()
                .stack_size(STACK)
                .spawn_scoped(scope, move || {
                    let mut state = init();
                    while !failed.load(Ordering::Relaxed) {
                        let next = items.lock().unwrap_or_else(PoisonError::into_inner).next();
                        let Some((sequence, item)) = next else { break };
                        let output = produce(&mut state, item);
                        // The receiver hangs up only once it has failed, and the error is
                        // its.
                        if sender.send((sequence, output)).is_err() {
                            failed.store(true, Ordering::Relaxed);
                        }
                    }
                })?;
        }
        drop(sender);

        let mut early = BTreeMap::new();
        let mut next = 0;
        let mut outcome = Ok(());
        for (sequence, output) in &receiver {
            early.insert(sequence, output);
            while let Some(output) = early.remove(&next) {
                next += 1;
                outcome = output.and_then(|output| output.map_or(Ok(()), &mut consume));
                if outcome.is_err() {
                    break;
                }
            }
            if outcome.is_err() {
                break;
            }
        }
        if outcome.is_err() {
            failed.store(true, Ordering::Relaxed);
        }
        drop(receiver);
        outcome
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_over_in_the_order_of_the_items_and_passes_over_none() {
        let mut seen = Vec::new();
        ordered(
            0..1000_u32,
            || (),
            |(), n| Ok((n % 3 != 0).then_some(n * 2)),
            |n| {
                seen.push(n);
                Ok(())
            },
        )
        .unwrap();
        let expected: Vec<u32> = (0..1000).filter(|n| n % 3 != 0).map(|n| n * 2).collect();
        assert_eq!(seen, expected);
    }

    #[test]
    fn stops_at_the_first_error() {
        let outcome = ordered(
            0..1000_u32,
            || (),
            |(), n| {
                if n == 500 {
                    Err(ImportError::UnknownCrs)
                } else {
                    Ok(Some(n))
                }
            },
            |_| Ok(()),
        );
        assert!(matches!(outcome, Err(ImportError::UnknownCrs)));
    }
}
