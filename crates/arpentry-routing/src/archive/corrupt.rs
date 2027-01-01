//! What a reader makes of an archive whose bytes are not the ones that were written.

use super::{HEADER_LENGTH, Layout, write};
use crate::graph::tests::grid;
use crate::hierarchy::Contracted;
use crate::{Point, Profile, Router};

/// Asks an archive everything a Worker asks one. The blocks have no checksum, so an answer
/// may be wrong, and an error may be any; what neither may be is a panic or a loop.
async fn ask(archive: &[u8], [a, b]: [Point; 2]) {
    let Ok(router) = Router::open(archive).await else {
        return;
    };
    let _ = router.route(a, &[], b).await;
    let _ = router.matrix(&[a, b]).await;
    let _ = router.area([7.0, 46.0, 7.02, 46.01]).await;
    let _ = router.areas().await;
}

#[tokio::test]
async fn an_archive_with_a_byte_wrong_or_its_end_missing_is_answered_or_refused() {
    let contracted = Contracted::new(grid(12));
    let ends = [0, 143].map(|vertex| contracted.graph().point(vertex));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("car.routing");
    let layout = Layout {
        leaf: 16,
        top: 400,
        piece: 400,
        through: 400,
        zoom: 14,
    };
    write(&contracted.customize(Profile::Car), layout, &path).unwrap();
    let archive = std::fs::read(&path).unwrap();
    // Every byte of the header, and of the rest as many as a test has time for: all of them
    // take half a minute.
    let rest = (HEADER_LENGTH..archive.len()).step_by(37);
    for at in (0..HEADER_LENGTH).chain(rest) {
        for flip in [0x01, 0xff] {
            let mut archive = archive.clone();
            archive[at] ^= flip;
            ask(&archive, ends).await;
        }
        ask(&archive[..at], ends).await;
    }
}
