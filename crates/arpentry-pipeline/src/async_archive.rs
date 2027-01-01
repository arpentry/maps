//! An archive read by awaiting, answering every zoom a map is drawn at.

use std::sync::Arc;

use arpentry_maplibre::vectortile;
use arpentry_pmtiles::{AsyncReadAt, AsyncReader, Compression, Header, TileCoord, TileType};

use crate::overzoom::{Ancestor, Ancestors, ancestor_of};
use crate::source::TileError;

/// An archive of vector tiles on a source that is awaited -- a bucket, a file behind a
/// blocking pool -- answering its own zooms as stored and the zooms below its deepest by
/// cutting them out of the deepest, down to a limit.
///
/// This is the archive a server or a worker sits over. Up to the archive's deepest zoom a
/// tile is the bytes the archive holds, passed through untouched. Below it, the tile at the
/// deepest zoom above the one asked for is decoded once, kept with the most recently
/// decoded others, and the part of it covering the asked-for tile is cut out and
/// magnified, as [`Overzoom`](crate::Overzoom) does for the relief. An archive whose
/// deepest tiles were written at a fine extent keeps that precision all the way down.
///
/// Tiles come out compressed as the archive compresses its own, so that a stored tile and
/// a cut one are served alike.
pub struct AsyncArchive<S> {
    reader: AsyncReader<S>,
    /// The deepest zoom answered; below it there is nothing.
    to: u8,
    ancestors: Ancestors,
}

impl<S: AsyncReadAt> AsyncArchive<S> {
    /// Opens an archive of vector tiles, reading its header and root directory, and
    /// answers zooms down to `to`.
    ///
    /// # Errors
    ///
    /// When the source cannot be read, is not an archive, holds tiles other than vector
    /// tiles, or compresses them in a way this crate cannot reproduce for the tiles it
    /// cuts: gzip and none are answered, brotli and zstd refused.
    pub async fn open(source: S, to: u8) -> Result<Self, TileError> {
        let reader = AsyncReader::new(source).await?;
        let header = reader.header();
        let refuse = |detail: &str| {
            TileError::Archive(arpentry_pmtiles::Error::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                detail,
            )))
        };
        if header.tile_type != TileType::Mvt {
            return Err(refuse("the archive does not hold vector tiles"));
        }
        if !matches!(
            header.tile_compression,
            Compression::Gzip | Compression::None
        ) {
            return Err(refuse(
                "the archive's tiles are compressed in a way cut tiles cannot be",
            ));
        }
        Ok(Self {
            reader,
            to,
            ancestors: Ancestors::new(),
        })
    }

    /// What the archive says about its tileset.
    #[must_use]
    pub fn header(&self) -> &Header {
        self.reader.header()
    }

    /// The deepest zoom answered.
    #[must_use]
    pub fn to(&self) -> u8 {
        self.to
    }

    /// The archive's JSON metadata, which an export writes as the tile description.
    ///
    /// # Errors
    ///
    /// When the section cannot be read or is not what it should be.
    pub async fn metadata(&self) -> Result<String, TileError> {
        Ok(self.reader.metadata().await?)
    }

    /// The tile at `coord`, compressed as the archive compresses its tiles, or `None`
    /// where there is nothing: no tile stored there, no ancestor to cut from, or a zoom
    /// past the limit.
    ///
    /// # Errors
    ///
    /// When the source cannot be read, or a tile it holds is not a vector tile.
    pub async fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>, TileError> {
        let deepest = self.reader.header().max_zoom;
        if coord.z() <= deepest {
            return Ok(self.reader.tile(coord).await?);
        }
        if coord.z() > self.to {
            return Ok(None);
        }
        let Some(at) = ancestor_of(coord, deepest) else {
            return Ok(None);
        };
        let Some(ancestor) = self.ancestor(at).await? else {
            return Ok(None);
        };
        let cut = vectortile::encode(&ancestor.cut(at, coord));
        Ok(Some(self.reader.header().tile_compression.compress(&cut)?))
    }

    /// The decoded tile at the deepest zoom a coordinate is cut from, read through the
    /// source the first time.
    async fn ancestor(&self, at: TileCoord) -> Result<Option<Arc<Ancestor>>, TileError> {
        if let Some(tile) = self.ancestors.get(at) {
            return Ok(Some(tile));
        }
        let Some(stored) = self.reader.tile(at).await? else {
            return Ok(None);
        };
        let bytes = self.reader.header().tile_compression.decompress(&stored)?;
        let tile = Arc::new(Ancestor::decode(&bytes)?);
        self.ancestors.insert(at, Arc::clone(&tile));
        Ok(Some(tile))
    }
}

impl<S> std::fmt::Debug for AsyncArchive<S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AsyncArchive")
            .field("to", &self.to)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use arpentry_maplibre::vectortile::{EXTENT, Feature, Layer, Tile, Value};
    use arpentry_pmtiles::Writer;
    use geo::polygon;

    use super::*;

    fn coord(z: u8, x: u32, y: u32) -> TileCoord {
        TileCoord::new(z, x, y).unwrap()
    }

    /// An archive of one tile at zoom 2, gzipped, holding a square in its north-west
    /// quarter that stops short of the centre by more than a child's buffer.
    fn archive() -> Vec<u8> {
        archive_at(EXTENT)
    }

    /// The same archive, written in whatever units are asked for.
    fn archive_at(extent: u32) -> Vec<u8> {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("two.pmtiles");
        let mut writer = Writer::create(&path).unwrap();
        writer.set_metadata(r#"{"name":"two"}"#);
        let half = f64::from(extent / 4);
        let tile = Tile {
            layers: vec![Layer {
                name: "water".into(),
                extent,
                features: vec![Feature {
                    id: None,
                    tags: vec![("kind".into(), Value::from("sea"))],
                    geometry: polygon![(x: 0.0, y: 0.0), (x: half, y: 0.0), (x: half, y: half), (x: 0.0, y: half)]
                        .into(),
                }],
            }],
        };
        let gzipped = Compression::Gzip
            .compress(&vectortile::encode(&tile))
            .unwrap();
        writer.add_tile(coord(2, 1, 1), &gzipped).unwrap();
        writer.finish().unwrap();
        std::fs::read(&path).unwrap()
    }

    /// A cut is a magnification, so the grid a tile arrives on is the deepest stored tile's
    /// grid divided by the magnification -- and that is what decides whether a line is
    /// straight at the zooms nobody stored. Six zooms down, as zoom 14 is from zoom 20, a
    /// tile written in display units would put its vertices eight screen pixels apart; the
    /// extent the export writes the deepest zoom in has to survive the cut for that not to
    /// happen.
    #[tokio::test]
    async fn a_tile_cut_from_a_finely_written_one_arrives_finer_than_a_pixel() {
        const DEPTH: u32 = 6;
        let fine = EXTENT * 64;
        let archive = AsyncArchive::open(archive_at(fine), 8).await.unwrap();

        // Six zooms below the stored tile, over the corner of the square, so the cut holds
        // vertices of its own rather than a tile covered whole.
        let corner = coord(2 + u8::try_from(DEPTH).unwrap(), 64 + 16, 64 + 16);
        let cut = archive.tile(corner).await.unwrap().unwrap();
        let decoded = vectortile::decode(&Compression::Gzip.decompress(&cut).unwrap()).unwrap();

        assert_eq!(
            decoded.layers[0].extent, fine,
            "the cut keeps the units it was given"
        );
        let step = 2u32.pow(DEPTH);
        assert!(
            f64::from(fine / step) >= crate::tile::TILE_PIXELS,
            "the stretch lands on a lattice of {step} units in a tile of {fine}: \
             {} units a pixel, and a pixel is what a reader sees",
            f64::from(fine / step) / crate::tile::TILE_PIXELS
        );
    }

    #[tokio::test]
    async fn passes_stored_tiles_through_and_cuts_the_deeper_ones() {
        let bytes = archive();
        let archive = AsyncArchive::open(bytes, 4).await.unwrap();
        assert_eq!(archive.header().max_zoom, 2);
        assert_eq!(archive.metadata().await.unwrap(), r#"{"name":"two"}"#);

        let stored = archive.tile(coord(2, 1, 1)).await.unwrap().unwrap();
        let decoded = vectortile::decode(&Compression::Gzip.decompress(&stored).unwrap()).unwrap();
        assert_eq!(decoded.layers[0].features.len(), 1);
        assert_eq!(archive.tile(coord(2, 0, 0)).await.unwrap(), None);

        // The north-west child of the stored tile holds the square; the south-east one
        // keeps the layer and has nothing in it, its buffer included.
        let covered = archive.tile(coord(3, 2, 2)).await.unwrap().unwrap();
        let decoded = vectortile::decode(&Compression::Gzip.decompress(&covered).unwrap()).unwrap();
        assert_eq!(decoded.layers[0].features.len(), 1);
        assert_eq!(
            decoded.layers[0].features[0].tags,
            vec![("kind".to_owned(), Value::from("sea"))]
        );
        let empty = archive.tile(coord(3, 3, 3)).await.unwrap().unwrap();
        let decoded = vectortile::decode(&Compression::Gzip.decompress(&empty).unwrap()).unwrap();
        assert!(decoded.layers[0].features.is_empty());

        assert!(archive.tile(coord(4, 4, 4)).await.unwrap().is_some());
        assert_eq!(
            archive.tile(coord(5, 8, 8)).await.unwrap(),
            None,
            "past the limit"
        );
        assert_eq!(
            archive.tile(coord(3, 0, 0)).await.unwrap(),
            None,
            "no ancestor"
        );
    }

    #[tokio::test]
    async fn refuses_what_it_cannot_serve() {
        assert!(
            AsyncArchive::open(b"not an archive".to_vec(), 4)
                .await
                .is_err()
        );
    }
}
