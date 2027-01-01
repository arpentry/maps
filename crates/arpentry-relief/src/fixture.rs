//! A small archive of Terrarium tiles over a surface, for the tests.
//!
//! The land is a plane, linear in the position on the world, so that a sample interpolated
//! anywhere between pixels is known exactly and a contour of it is a straight line. The
//! sea is a basin, a cone falling to four kilometres below sea level at the centre of the
//! world and dry beyond it, so that one archive holds tiles of every depth and tiles of
//! dry ground.

use std::io::Cursor;
use std::path::Path;

use arpentry_dem::Encoding;
use arpentry_pmtiles::{Compression, TileCoord, TileId, TileType, Writer};

/// The side of a tile of the archive, in pixels.
pub(crate) const TILE_SIZE: u32 = 64;

/// The deepest zoom level of the archive.
pub(crate) const MAX_ZOOM: u8 = 3;

/// An elevation at a position on the world, `u` eastwards and `v` southwards from the
/// north-west corner, each in `0..1`.
pub(crate) type Surface = fn(u: f64, v: f64) -> f64;

/// The plane: the land rising to the east and, twice as fast, to the south.
pub(crate) fn elevation(u: f64, v: f64) -> f64 {
    1000.0 * u + 2000.0 * v
}

/// The basin: sea level from halfway out, falling to 4000 metres down at the centre.
pub(crate) fn basin(u: f64, v: f64) -> f64 {
    -4000.0 * (1.0 - 2.0 * (u - 0.5).hypot(v - 0.5)).max(0.0)
}

/// Writes every tile up to [`MAX_ZOOM`] of a surface to an archive at `path`, as PNG or
/// WebP.
pub(crate) fn write(path: &Path, tile_type: TileType, surface: Surface) {
    let mut writer = Writer::create(path).unwrap();
    writer.set_tile_type(tile_type);
    writer.set_tile_compression(Compression::None);
    writer.set_metadata(r#"{"attribution":"a surface"}"#);
    let count: u64 = (0..=MAX_ZOOM).map(|z| 1 << (2 * z)).sum();
    for id in 0..count {
        let coord = TileCoord::from(TileId::new(id).unwrap());
        writer
            .add_tile(coord, &tile(coord, tile_type, surface))
            .unwrap();
    }
    writer.finish().unwrap();
}

/// The pixels of a tile, in row-major RGB, encoded as an image.
fn tile(coord: TileCoord, tile_type: TileType, surface: Surface) -> Vec<u8> {
    let world = f64::from(TILE_SIZE << coord.z());
    let mut pixels = Vec::with_capacity((TILE_SIZE * TILE_SIZE * 3) as usize);
    for j in 0..TILE_SIZE {
        for i in 0..TILE_SIZE {
            let u = (f64::from(coord.x() * TILE_SIZE + i) + 0.5) / world;
            let v = (f64::from(coord.y() * TILE_SIZE + j) + 0.5) / world;
            pixels.extend(Encoding::Terrarium.encode(surface(u, v)));
        }
    }
    let mut bytes = Vec::new();
    match tile_type {
        TileType::Png => {
            let mut encoder = png::Encoder::new(&mut bytes, TILE_SIZE, TILE_SIZE);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&pixels).unwrap();
        }
        TileType::Webp => {
            image_webp::WebPEncoder::new(Cursor::new(&mut bytes))
                .encode(&pixels, TILE_SIZE, TILE_SIZE, image_webp::ColorType::Rgb8)
                .unwrap();
        }
        other => panic!("no fixture encodes {other} tiles"),
    }
    bytes
}
