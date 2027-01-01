//! Terrain tiles: archives of elevation encoded as images, such as Mapterhorn's.
//!
//! [`decode`] turns one tile's image into a [`Grid`] of elevations, whatever reads the
//! archive. [`Terrain`] reads elevation at points: it opens an archive, and hands out its
//! deepest tiles, decoded, each able to answer the elevation anywhere over it. A caller with
//! many points groups them by [`Terrain::coord`] and decodes each tile once, on whatever
//! threads it has.

// Pixel positions are `f64` until they are clamped into a tile, whose side is a `usize`.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use std::io::Cursor;
use std::path::Path;

use arpentry_pmtiles::{Reader, TileCoord, TileType};

use crate::{Encoding, Grid};

/// What can go wrong reading a terrain archive.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read the archive")]
    Archive(#[from] arpentry_pmtiles::Error),
    #[error("cannot decode a tile: {0}")]
    Image(String),
    /// The archive holds tiles of a type no terrain is published in.
    #[error("the archive holds {0} tiles, which are not terrain")]
    NotTerrain(TileType),
    #[error("the archive holds no tiles")]
    Empty,
}

/// The widest tile that is decoded, in pixels. Terrain is published in tiles of 256 to 1024;
/// an image that claims far more is corrupt, and would be given the memory it claims.
const MAX_SIDE: u32 = 4096;

/// Decodes the image of a terrain tile, already decompressed, into the elevation of every
/// pixel, in metres.
///
/// # Errors
///
/// Fails if the image cannot be decoded, is not square, is more than 4096 pixels wide, has
/// fewer than three colour bands, or is of a type terrain is not published in.
pub fn decode(tile_type: TileType, bytes: &[u8], encoding: Encoding) -> Result<Grid, Error> {
    let image = |error: &dyn std::fmt::Display| Error::Image(error.to_string());
    let (side, channels, pixels) = match tile_type {
        TileType::Webp => {
            let mut decoder =
                image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(|e| image(&e))?;
            let side = square(decoder.dimensions())?;
            let channels = if decoder.has_alpha() { 4 } else { 3 };
            let length = decoder
                .output_buffer_size()
                .ok_or_else(|| Error::Image("tile too large".into()))?;
            let mut pixels = vec![0; length];
            decoder.read_image(&mut pixels).map_err(|e| image(&e))?;
            (side, channels, pixels)
        }
        TileType::Png => {
            let mut decoder = png::Decoder::new(Cursor::new(bytes));
            decoder.set_transformations(png::Transformations::normalize_to_color8());
            let mut reader = decoder.read_info().map_err(|e| image(&e))?;
            let side = square(reader.info().size())?;
            let length = reader
                .output_buffer_size()
                .ok_or_else(|| Error::Image("tile too large".into()))?;
            let mut pixels = vec![0; length];
            let info = reader.next_frame(&mut pixels).map_err(|e| image(&e))?;
            let channels = info.color_type.samples();
            if channels < 3 {
                return Err(Error::Image(format!(
                    "a terrain tile has three colour bands, not {channels}"
                )));
            }
            pixels.truncate(info.buffer_size());
            (side, channels, pixels)
        }
        other => return Err(Error::NotTerrain(other)),
    };
    Ok(encoding.decode_grid(
        side,
        side,
        pixels
            .chunks_exact(channels)
            .map(|pixel| [pixel[0], pixel[1], pixel[2]]),
    ))
}

/// The side of a tile of these dimensions, once they are known to be those of one.
fn square((width, height): (u32, u32)) -> Result<usize, Error> {
    if width != height {
        return Err(Error::Image(format!(
            "a tile of {width} by {height} pixels is not square"
        )));
    }
    if !(1..=MAX_SIDE).contains(&width) {
        return Err(Error::Image(format!(
            "a tile is 1 to {MAX_SIDE} pixels wide, not {width}"
        )));
    }
    Ok(width as usize)
}

/// An archive of Terrarium tiles, read for the elevation of points at its deepest zoom.
#[derive(Debug)]
pub struct Terrain {
    archive: Reader,
}

impl Terrain {
    /// Opens an archive of Terrarium tiles, as PNG or WebP.
    ///
    /// # Errors
    ///
    /// Fails if the archive cannot be read, or holds tiles that are not terrain.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let archive = Reader::open(path)?;
        match archive.header().tile_type {
            TileType::Webp | TileType::Png => Ok(Terrain { archive }),
            other => Err(Error::NotTerrain(other)),
        }
    }

    /// The zoom elevation is read at: the deepest the archive holds.
    #[must_use]
    pub fn zoom(&self) -> u8 {
        self.archive.header().max_zoom
    }

    /// The tile at the deepest zoom over a point in degrees.
    ///
    /// # Panics
    ///
    /// Never: the position is clamped into the world first.
    #[must_use]
    pub fn coord(&self, lon: f64, lat: f64) -> TileCoord {
        let zoom = self.zoom();
        let (x, y) = world(lon, lat, f64::from(1u32 << zoom));
        let limit = f64::from((1u32 << zoom) - 1);
        TileCoord::new(zoom, x.clamp(0.0, limit) as u32, y.clamp(0.0, limit) as u32)
            .expect("a tile clamped into its zoom")
    }

    /// A tile of the archive, decoded, or `None` where the archive holds none.
    ///
    /// # Errors
    ///
    /// Fails if the tile cannot be read or decoded.
    pub fn tile(&self, coord: TileCoord) -> Result<Option<TerrainTile>, Error> {
        let header = self.archive.header();
        let Some(bytes) = self.archive.tile(coord)? else {
            return Ok(None);
        };
        let bytes = header.tile_compression.decompress(&bytes)?;
        let grid = decode(header.tile_type, &bytes, Encoding::Terrarium)?;
        Ok(Some(TerrainTile { coord, grid }))
    }
}

/// One decoded tile of a terrain archive.
#[derive(Debug, Clone)]
pub struct TerrainTile {
    coord: TileCoord,
    grid: Grid,
}

impl TerrainTile {
    #[must_use]
    pub fn coord(&self) -> TileCoord {
        self.coord
    }

    /// The elevation at a point in degrees, in metres, interpolated bilinearly between the
    /// centres of the four pixels around it.
    ///
    /// A point past the outer pixel centres reads the tile's edge rather than the next
    /// tile: half a pixel of extrapolation, which at Mapterhorn's zoom 12 is under ten
    /// metres of ground. A point outside the tile is clamped to its border the same way.
    #[must_use]
    pub fn elevation(&self, lon: f64, lat: f64) -> f64 {
        let size = self.grid.width();
        let scale = (size as f64) * f64::from(1u32 << self.coord.z());
        let (x, y) = world(lon, lat, scale);
        let limit = (size - 1) as f64;
        let px = (x - f64::from(self.coord.x()) * size as f64 - 0.5).clamp(0.0, limit);
        let py = (y - f64::from(self.coord.y()) * size as f64 - 0.5).clamp(0.0, limit);
        let (x0, y0) = (px.floor() as usize, py.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(size - 1), (y0 + 1).min(size - 1));
        let (fx, fy) = (px - x0 as f64, py - y0 as f64);
        let at = |x: usize, y: usize| self.grid.get(x, y).unwrap_or(f64::NAN);
        let top = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
        let bottom = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
        top * (1.0 - fy) + bottom * fy
    }
}

/// A point's position in a world `size` units wide, in the XYZ scheme: `y` grows southwards.
fn world(lon: f64, lat: f64, size: f64) -> (f64, f64) {
    let x = (lon + 180.0) / 360.0 * size;
    let lat = lat.clamp(-85.051_128_78, 85.051_128_78).to_radians();
    let y = (1.0 - lat.tan().asinh() / std::f64::consts::PI) / 2.0 * size;
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG that is a header and an empty body: all that is read before pixels are.
    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        writer.write_chunk(png::chunk::IDAT, &[]).unwrap();
        drop(writer);
        bytes
    }

    #[test]
    fn refuses_a_shape_no_tile_has_before_making_room_for_it() {
        let side = 1 << 20;
        for (width, height, reason) in [(side, side, "pixels wide"), (256, 512, "not square")] {
            let error =
                decode(TileType::Png, &png_of(width, height), Encoding::Terrarium).unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[test]
    fn a_pixel_centre_reads_its_own_value() {
        // A tile 4 pixels wide at zoom 0, the elevation its column index times ten.
        let tile = TerrainTile {
            coord: TileCoord::new(0, 0, 0).unwrap(),
            grid: Grid::from_fn(4, 4, |x, _| x as f64 * 10.0),
        };
        // Pixel 1's centre is 1.5 of 4 units across the world: longitude -45.
        assert!((tile.elevation(-45.0, 0.0) - 10.0).abs() < 1e-9);
        // Half way between pixels 1 and 2.
        assert!((tile.elevation(0.0, 0.0) - 15.0).abs() < 1e-9);
        // Past the last centre, the edge.
        assert!((tile.elevation(179.0, 0.0) - 30.0).abs() < 1e-9);
    }
}
