//! A map document, opened over a data directory.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use arpentry_collection::{CollectionError, Rect, mercator};
use arpentry_maplibre::map::{self, MapSpec, Relief};
use arpentry_maplibre::style::Style;
use arpentry_maplibre::tilejson::TileJson;
use arpentry_maplibre::tileset::Tileset;

use crate::overzoom::Overzoom;
use crate::render::Renderer;
use crate::source::{Archive, Concat, Drawn, TileSource};

/// A map ready to be drawn: its document, what is derived from it, and the tiles it
/// describes -- the renderer over the data directory, followed by the relief archives the
/// document names, laid end to end.
///
/// Serving and exporting both draw from one of these, which is what makes a tile the same
/// bytes whichever way it was made.
#[derive(Debug)]
pub struct Map {
    spec: MapSpec,
    style: Style,
    tileset: Tileset,
    tiles: Concat,
}

/// Why a map cannot be opened: everything a document or a data directory can get wrong,
/// found before a tile is drawn.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    #[error("{0}")]
    Document(#[from] arpentry_maplibre::Error),

    #[error("the layer '{layer}' reads '{collection}': {error}")]
    Collection {
        layer: String,
        collection: String,
        #[source]
        error: CollectionError,
    },

    #[error("the filter of the layer '{layer}' cannot be evaluated per feature: {detail}")]
    Filter { layer: String, detail: String },

    #[error("cannot open the {block} archive {}: {error}", .path.display())]
    Archive {
        block: &'static str,
        path: PathBuf,
        #[source]
        error: arpentry_pmtiles::Error,
    },
}

impl Map {
    /// Opens a parsed document over a data directory, with relief archives found relative
    /// to `base`. Reading the document is the caller's: it may be JSON or the modules it is
    /// evaluated from, which is not a decision a map makes.
    ///
    /// # Errors
    ///
    /// An [`OpenError`] for anything the document or the data directory gets wrong.
    pub fn from_spec(spec: MapSpec, base: &Path, data: &Path) -> Result<Self, OpenError> {
        let last = spec.source.maxzoom;
        Self::from_spec_to(spec, base, data, last)
    }

    /// As [`from_spec`](Self::from_spec), but writes tiles only through `last`, whose tiles
    /// carry what the document draws through its own maxzoom so that a reader can cut the
    /// deeper zooms out of them: see [`map::tileset_to`].
    ///
    /// # Errors
    ///
    /// As [`from_spec`](Self::from_spec).
    pub fn from_spec_to(
        spec: MapSpec,
        base: &Path,
        data: &Path,
        last: u8,
    ) -> Result<Self, OpenError> {
        let style = map::style(&spec)?;
        let tileset = map::tileset_to(&spec, last)?;
        let mut sources: Vec<Box<dyn TileSource>> = vec![Box::new(Renderer::open(&tileset, data)?)];
        for relief in Relief::ALL {
            let Some(elevation) = spec.elevation(relief) else {
                continue;
            };
            let path = base.join(&elevation.tiles);
            let archive = Archive::open(&path).map_err(|error| OpenError::Archive {
                block: relief.block(),
                path,
                error,
            })?;
            // A relief is traced as deep as its elevation carries detail, which is rarely as
            // deep as the map is drawn: terrain stops around zoom 12 and the sea floor much
            // higher. The relief travels inside the map's own tiles, so a reader cannot
            // overzoom it the way it would a source that stops early -- it would simply see
            // the shading end mid-map. Stretching it here is what a reader would have done.
            let deepest = elevation.maxzoom.unwrap_or(spec.source.maxzoom);
            let traced = archive.max_zoom();
            let tiles: Box<dyn TileSource> = if deepest > traced {
                Box::new(Overzoom::new(archive, traced, deepest))
            } else {
                Box::new(archive)
            };
            // And each of its layers only at the zooms the style draws it, which the
            // tileset says: the archive holds more than any zoom draws.
            let drawn = relief
                .layers()
                .into_iter()
                .filter_map(|id| {
                    let layer = tileset.layer(id)?;
                    Some((id.to_owned(), layer.minzoom?..=layer.maxzoom?))
                })
                .collect();
            sources.push(Box::new(Drawn::new(tiles, drawn)));
        }
        Ok(Self {
            spec,
            style,
            tileset,
            tiles: Concat::new(sources),
        })
    }

    /// The tiles the map describes.
    #[must_use]
    pub fn tiles(&self) -> &dyn TileSource {
        &self.tiles
    }

    /// The zoom levels tiles are made for.
    #[must_use]
    pub fn zooms(&self) -> RangeInclusive<u8> {
        self.spec.source.minzoom..=self.spec.source.maxzoom
    }

    /// The extent tiles are made for, in metres, as the document declares it; `None` where
    /// it declares none and the tiles are wherever the data is.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        let [west, south, east, north] = self
            .spec
            .source
            .bounds
            .as_deref()
            .and_then(|bounds| <[f64; 4]>::try_from(bounds).ok())?;
        Some(Rect::new(
            mercator::from_degrees(west, south),
            mercator::from_degrees(east, north),
        ))
    }

    /// The document.
    #[must_use]
    pub fn spec(&self) -> &MapSpec {
        &self.spec
    }

    /// The style a MapLibre renderer draws the tiles with.
    #[must_use]
    pub fn style(&self) -> &Style {
        &self.style
    }

    /// What the tiles hold, as a browser is shown it.
    #[must_use]
    pub fn tilejson(&self) -> TileJson {
        TileJson::from(&self.tileset)
    }
}
