//! Reading elevation from a GeoTIFF.
//!
//! A GeoTIFF is a TIFF whose tags place its pixels on the ground: an affine transform from
//! pixel to model coordinates, and the coordinate reference system the model is in. The
//! container and its codecs are the `tiff` crate's business; what this module adds is the
//! placement, and a way to read the elevation over a map tile without knowing how the file
//! is laid out.
//!
//! ```no_run
//! use arpentry_dem::geotiff::GeoTiff;
//! use arpentry_dem::mercator;
//!
//! # fn main() -> Result<(), arpentry_dem::geotiff::Error> {
//! let mut dem = GeoTiff::open("switzerland.tif")?;
//! // The elevation over a tile, 256 samples on a side, in the projection of the tile.
//! let grid = dem.sample(mercator::tile_bounds(12, 2138, 1447), 256, 256)?;
//! # Ok(()) }
//! ```

// Pixel positions are `i64` so that a window may reach outside the file, and every
// conversion back to `usize` follows a clip to the file, whose sides are `u32`. The one
// conversion from `f64` saturates on purpose, for positions far outside the file.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek};
use std::path::Path;

use geo::{Coord, Rect};
use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;

use crate::{Grid, mercator};

/// What a GeoTIFF is read from: anything that can be read at a position, sent to another
/// thread if the reader is. One name for it, so the reader is one type whatever it is over.
pub trait Source: Read + Seek + Send {}

impl<T: Read + Seek + Send> Source for T {}

/// Anything that can go wrong while opening or reading a GeoTIFF.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file could not be read.
    #[error("i/o error")]
    Io(#[from] io::Error),

    /// The TIFF could not be decoded.
    #[error("malformed tiff")]
    Tiff(#[from] tiff::TiffError),

    /// The TIFF carries no usable placement: neither a tiepoint with a pixel scale nor a
    /// transformation, or one that maps every pixel to the same point.
    #[error("the tiff is not georeferenced")]
    NotGeoreferenced,

    /// The TIFF does not say which coordinate reference system its model is in.
    #[error("the tiff does not declare a coordinate reference system")]
    UnknownCrs,

    /// The model is in a coordinate reference system this reader cannot project from. Only
    /// geographic coordinates on a WGS 84 compatible datum and Web Mercator are read.
    #[error("unsupported coordinate reference system: EPSG:{0}")]
    UnsupportedCrs(u16),

    /// The pixels are laid out in a way this reader does not handle, such as several bands.
    #[error("unsupported tiff: {0}")]
    Unsupported(&'static str),
}

/// The result of opening or reading a GeoTIFF.
pub type Result<T> = std::result::Result<T, Error>;

/// The coordinate reference system a GeoTIFF places its pixels in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crs {
    /// Longitude and latitude in degrees, on WGS 84 or a datum within a metre of it.
    Geographic,
    /// Web Mercator (EPSG:3857), in metres.
    WebMercator,
}

/// The geographic reference systems read as WGS 84 longitude and latitude.
///
/// The modern continental datums are realisations of the same terrestrial frame and lie
/// within a metre of WGS 84, which is far below the resolution of any elevation model
/// published in them. Older datums are not: ED50 is a hundred metres off, and a file in one
/// is refused rather than quietly shifted.
const GEOGRAPHIC_CODES: [u16; 9] = [
    4326, // WGS 84
    4979, // WGS 84 with ellipsoidal height
    4258, // ETRS89
    4269, // NAD83
    4152, // NAD83(HARN)
    4759, // NAD83(NSRS2007)
    6318, // NAD83(2011)
    4283, // GDA94
    7844, // GDA2020
];

/// The codes under which Web Mercator has been published. A GeoTIFF key holds a short, so
/// the informal 900913 cannot appear in one.
const WEB_MERCATOR_CODES: [u16; 2] = [3857, 3785];

/// What a read of more pixels than can be held, or counted, fails with.
const TOO_LARGE: Error = Error::Unsupported("a window larger than memory");

/// How many decoded chunks are kept.
///
/// A tile at a high zoom falls within one chunk, and its neighbours within the same one, so
/// the chunk decoded for one tile serves the next. A 512 by 512 chunk is 2 MiB as `f64`, so
/// this bounds the cache at 64 MiB for such a file, and far less for a stripped one.
const CACHE_CHUNKS: usize = 32;

/// A GeoTIFF open for reading.
///
/// The reader decodes the chunks -- strips or tiles -- a read touches, and keeps the most
/// recently used ones, so reading a map tile costs the chunks under it once. Only the first
/// image of the file is read: overviews, where a file carries them, are not yet used, so a
/// read over a large area at a low zoom decodes the full resolution beneath it.
///
/// Every sample comes back as `f64`, whatever the file stores, and a sample equal to the
/// file's declared no-data value comes back as not a number.
///
/// A read holds the pixels under it at once, eight bytes each, and how many there are is
/// what the file says. One that lies can ask for more than there is: a program that reads
/// files it does not trust checks [`width`](Self::width) and [`height`](Self::height) first.
///
/// Reading takes `&mut self`: the decoder holds one position in the file and the cache is
/// filled as it goes. A server answering requests in parallel opens one reader per thread,
/// which is the file's page cache being shared rather than copied.
pub struct GeoTiff {
    decoder: Decoder<Box<dyn Source>>,
    width: u32,
    height: u32,
    chunk_width: u32,
    chunk_height: u32,
    chunks_across: u32,
    /// Pixel corner `(column, row)` to model coordinates.
    to_model: Affine,
    /// Model coordinates to pixel `(column, row)`, where integers are pixel corners.
    to_pixel: Affine,
    crs: Crs,
    nodata: Option<f64>,
    cache: HashMap<u32, Vec<f64>>,
    /// The cached chunks from the least to the most recently used.
    recency: VecDeque<u32>,
}

impl GeoTiff {
    /// Opens the GeoTIFF at a path.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::new(BufReader::new(File::open(path)?))
    }

    /// Opens a GeoTIFF over any seekable reader: a file, a buffer, a range-request client.
    pub fn new(reader: impl Source + 'static) -> Result<Self> {
        let reader: Box<dyn Source> = Box::new(reader);
        let mut decoder = Decoder::new(reader)?;
        let (width, height) = decoder.dimensions()?;

        let samples_per_pixel: u16 = decoder
            .find_tag_unsigned(Tag::SamplesPerPixel)?
            .unwrap_or(1);
        if samples_per_pixel != 1 {
            return Err(Error::Unsupported("more than one sample per pixel"));
        }

        let keys = GeoKeys::read(&mut decoder)?;
        let crs = keys.crs()?;
        let mut to_model = placement(&mut decoder)?;
        if keys.pixel_is_point() {
            // The placement refers to the centre of the first pixel; move it to the corner
            // so that every pixel is handled one way from here on.
            to_model = to_model.compose_shift(-0.5, -0.5);
        }
        let to_pixel = to_model.invert().ok_or(Error::NotGeoreferenced)?;

        let nodata = match decoder.find_tag(Tag::GdalNodata)? {
            Some(value) => value.into_string()?.trim_matches(['\0', ' ']).parse().ok(),
            None => None,
        };

        let (chunk_width, chunk_height) = decoder.chunk_dimensions();
        let chunks_across = width.div_ceil(chunk_width);

        Ok(Self {
            decoder,
            width,
            height,
            chunk_width,
            chunk_height,
            chunks_across,
            to_model,
            to_pixel,
            crs,
            nodata,
            cache: HashMap::new(),
            recency: VecDeque::new(),
        })
    }

    /// The number of pixels in a row.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The number of rows.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The coordinate reference system the pixels are placed in.
    #[must_use]
    pub fn crs(&self) -> Crs {
        self.crs
    }

    /// The extent of the pixels in model coordinates: degrees for a geographic file, metres
    /// for a Web Mercator one.
    #[must_use]
    pub fn bounds(&self) -> Rect<f64> {
        let (width, height) = (f64::from(self.width), f64::from(self.height));
        let corners = [(0.0, 0.0), (width, 0.0), (0.0, height), (width, height)]
            .map(|(x, y)| self.to_model.apply(Coord { x, y }));
        let mut min = corners[0];
        let mut max = corners[0];
        for corner in corners {
            min = Coord {
                x: min.x.min(corner.x),
                y: min.y.min(corner.y),
            };
            max = Coord {
                x: max.x.max(corner.x),
                y: max.y.max(corner.y),
            };
        }
        Rect::new(min, max)
    }

    /// Reads a window of pixels as they are stored, with no data as not a number. The
    /// window may reach outside the file, where it reads as not a number too.
    pub fn read(&mut self, x: i64, y: i64, width: usize, height: usize) -> Result<Grid> {
        let window = self.window(x, y, x + width as i64, y + height as i64)?;
        Ok(Grid::from_fn(width, height, |i, j| {
            window.get(x + i as i64, y + j as i64)
        }))
    }

    /// Samples the elevation over a Web Mercator rectangle into a grid of `width` by
    /// `height` samples, the first row along the northern edge.
    ///
    /// Each sample is taken at the centre of the cell it stands for, projected into the
    /// file's coordinates and interpolated bicubically from the sixteen pixels around it,
    /// so that a grid asked for at a finer resolution than the file has is smooth rather
    /// than stepped. Along the edges of the file the outermost pixels are repeated; a sample
    /// falling outside the file, or within reach of a no-data pixel, is not a number.
    pub fn sample(&mut self, area: Rect<f64>, width: usize, height: usize) -> Result<Grid> {
        let (crs, to_pixel) = (self.crs, self.to_pixel);
        let pixel_of = |position: Coord<f64>| {
            let model = match crs {
                Crs::WebMercator => position,
                Crs::Geographic => {
                    let (lon, lat) = mercator::unproject(position);
                    Coord { x: lon, y: lat }
                }
            };
            to_pixel.apply(model)
        };

        // The pixels the samples fall among, widened by the support of the interpolation.
        // Both projections are monotone along each axis, so the corners bound the rest.
        let (min, max) = (area.min(), area.max());
        let corners = [
            min,
            max,
            Coord { x: min.x, y: max.y },
            Coord { x: max.x, y: min.y },
        ]
        .map(pixel_of);
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for corner in corners {
            x0 = x0.min(corner.x);
            y0 = y0.min(corner.y);
            x1 = x1.max(corner.x);
            y1 = y1.max(corner.y);
        }
        let window = self.window(
            to_i64(x0.floor()).saturating_sub(2),
            to_i64(y0.floor()).saturating_sub(2),
            to_i64(x1.ceil()).saturating_add(3),
            to_i64(y1.ceil()).saturating_add(3),
        )?;

        let cell_width = area.width() / width as f64;
        let cell_height = area.height() / height as f64;
        Ok(Grid::from_fn(width, height, |i, j| {
            let position = Coord {
                x: min.x + (i as f64 + 0.5) * cell_width,
                y: max.y - (j as f64 + 0.5) * cell_height,
            };
            window.interpolate(pixel_of(position))
        }))
    }

    /// The pixels of the half-open window `[x0, x1)` by `[y0, y1)`, clipped to the file.
    fn window(&mut self, x0: i64, y0: i64, x1: i64, y1: i64) -> Result<Window> {
        let (width, height) = (i64::from(self.width), i64::from(self.height));
        let x0 = x0.clamp(0, width);
        let y0 = y0.clamp(0, height);
        let x1 = x1.clamp(x0, width);
        let y1 = y1.clamp(y0, height);
        // The file says how large it is, and may say more pixels than there is memory. That
        // is refused only as far as the allocator refuses it: a system that promises memory
        // it does not have lets the fill below run it out. The size of the file bounds
        // nothing, since chunks compress a thousandfold and may share their bytes.
        let count = ((x1 - x0) as usize)
            .checked_mul((y1 - y0) as usize)
            .ok_or(TOO_LARGE)?;
        let mut values = Vec::new();
        values.try_reserve_exact(count).map_err(|_| TOO_LARGE)?;
        values.resize(count, f64::NAN);
        let mut window = Window {
            x0,
            y0,
            width: (x1 - x0) as usize,
            height: (y1 - y0) as usize,
            file_width: width,
            file_height: height,
            values,
        };
        if window.values.is_empty() {
            return Ok(window);
        }

        let (chunk_width, chunk_height) =
            (i64::from(self.chunk_width), i64::from(self.chunk_height));
        for row in y0 / chunk_height..=(y1 - 1) / chunk_height {
            for column in x0 / chunk_width..=(x1 - 1) / chunk_width {
                let index = u32::try_from(row * i64::from(self.chunks_across) + column)
                    .map_err(|_| TOO_LARGE)?;
                let (data_width, data_height) = self.decoder.chunk_data_dimensions(index);
                let chunk = self.chunk(index)?;
                let chunk_x = column * chunk_width;
                let chunk_y = row * chunk_height;
                // The rows and columns of the chunk that fall within the window.
                let from_x = x0.max(chunk_x);
                let to_x = x1.min(chunk_x + i64::from(data_width));
                let from_y = y0.max(chunk_y);
                let to_y = y1.min(chunk_y + i64::from(data_height));
                for y in from_y..to_y {
                    let source =
                        ((y - chunk_y) * i64::from(data_width) + (from_x - chunk_x)) as usize;
                    let target = ((y - y0) * (x1 - x0) + (from_x - x0)) as usize;
                    let length = (to_x - from_x) as usize;
                    window.values[target..target + length]
                        .copy_from_slice(&chunk[source..source + length]);
                }
            }
        }
        Ok(window)
    }

    /// A decoded chunk, from the cache or from the file.
    fn chunk(&mut self, index: u32) -> Result<&[f64]> {
        if self.cache.contains_key(&index) {
            if let Some(position) = self.recency.iter().position(|&i| i == index) {
                self.recency.remove(position);
            }
        } else {
            // Samples narrower than a byte come back packed, several to a value. Those of 9 to
            // 15 bits, or of any other width between two types, the decoder refuses itself.
            if self.decoder.colortype()?.bit_depth() < 8 {
                return Err(Error::Unsupported("samples narrower than a byte"));
            }
            let values = to_f64(self.decoder.read_chunk(index)?, self.nodata);
            self.cache.insert(index, values);
            if self.cache.len() > CACHE_CHUNKS
                && let Some(evicted) = self.recency.pop_front()
            {
                self.cache.remove(&evicted);
            }
        }
        self.recency.push_back(index);
        Ok(&self.cache[&index])
    }
}

impl fmt::Debug for GeoTiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeoTiff")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("crs", &self.crs)
            .field("nodata", &self.nodata)
            .field("bounds", &self.bounds())
            .finish_non_exhaustive()
    }
}

/// The samples of a chunk as `f64`, with the no-data value as not a number.
#[expect(
    clippy::float_cmp,
    reason = "no data is an exact marker, not a measurement"
)]
fn to_f64(result: DecodingResult, nodata: Option<f64>) -> Vec<f64> {
    let values: Vec<f64> = match result {
        DecodingResult::U8(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::U16(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::U32(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::U64(v) => v.into_iter().map(|s| s as f64).collect(),
        DecodingResult::I8(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::I16(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::I32(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::I64(v) => v.into_iter().map(|s| s as f64).collect(),
        DecodingResult::F16(v) => v.into_iter().map(|s| f64::from(s.to_f32())).collect(),
        DecodingResult::F32(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::F64(v) => v,
    };
    match nodata {
        Some(nodata) if nodata.is_nan() => values,
        Some(nodata) => values
            .into_iter()
            .map(|value| if value == nodata { f64::NAN } else { value })
            .collect(),
        None => values,
    }
}

/// A truncation to `i64` that saturates, for positions far outside the file, and that turns
/// not a number into zero, which a window clipped to the file absorbs.
fn to_i64(value: f64) -> i64 {
    value as i64
}

/// The pixels of a rectangle of the file, held for the length of one read.
///
/// A grid spans a handful of chunks, and every one of its samples reads sixteen pixels
/// from them. Resolving each of those through the cache would be a million lookups for a
/// few chunks, so the rectangle is resolved once and indexed arithmetically afterwards.
struct Window {
    x0: i64,
    y0: i64,
    width: usize,
    height: usize,
    file_width: i64,
    file_height: i64,
    values: Vec<f64>,
}

impl Window {
    /// The pixel at a position of the file, or not a number outside the window.
    fn get(&self, x: i64, y: i64) -> f64 {
        let (i, j) = (x - self.x0, y - self.y0);
        if i < 0 || j < 0 || i >= self.width as i64 || j >= self.height as i64 {
            return f64::NAN;
        }
        self.values[j as usize * self.width + i as usize]
    }

    /// The value at a position in pixel coordinates, where integers are pixel corners,
    /// interpolated bicubically from the sixteen pixels around it. Beyond the edge of the
    /// file the outermost pixels repeat; outside the file altogether the value is not a
    /// number.
    fn interpolate(&self, pixel: Coord<f64>) -> f64 {
        if !(0.0..=self.file_width as f64).contains(&pixel.x)
            || !(0.0..=self.file_height as f64).contains(&pixel.y)
        {
            return f64::NAN;
        }
        // A pixel's value sits at its centre, half a pixel in from its corner.
        let s = pixel.x - 0.5;
        let t = pixel.y - 0.5;
        let i0 = s.floor();
        let j0 = t.floor();
        let (fx, fy) = (s - i0, t - j0);
        let (i0, j0) = (to_i64(i0), to_i64(j0));

        let mut columns = [0.0; 4];
        for (dj, column) in columns.iter_mut().enumerate() {
            let y = (j0 + dj as i64 - 1).clamp(0, self.file_height - 1);
            let mut row = [0.0; 4];
            for (di, value) in row.iter_mut().enumerate() {
                let x = (i0 + di as i64 - 1).clamp(0, self.file_width - 1);
                *value = self.get(x, y);
            }
            *column = cubic(row, fx);
        }
        cubic(columns, fy)
    }
}

/// Catmull-Rom interpolation between `p[1]` and `p[2]` at a fraction `x` of the way, with
/// `p[0]` and `p[3]` setting the slope at either end. A straight line through the four is
/// reproduced exactly, which is what keeps a resampled slope a slope.
fn cubic(p: [f64; 4], x: f64) -> f64 {
    p[1] + 0.5
        * x
        * (p[2] - p[0]
            + x * (2.0 * p[0] - 5.0 * p[1] + 4.0 * p[2] - p[3]
                + x * (3.0 * (p[1] - p[2]) + p[3] - p[0])))
}

/// A two-dimensional affine transform: `x' = a x + b y + c`, `y' = d x + e y + f`.
#[derive(Debug, Clone, Copy)]
struct Affine {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Affine {
    fn apply(self, p: Coord<f64>) -> Coord<f64> {
        Coord {
            x: self.a * p.x + self.b * p.y + self.c,
            y: self.d * p.x + self.e * p.y + self.f,
        }
    }

    /// The transform that first shifts its input by `(dx, dy)` and then applies this one.
    fn compose_shift(self, dx: f64, dy: f64) -> Self {
        Self {
            c: self.c + self.a * dx + self.b * dy,
            f: self.f + self.d * dx + self.e * dy,
            ..self
        }
    }

    /// The inverse, or `None` for a transform that collapses the plane.
    fn invert(self) -> Option<Self> {
        let det = self.a * self.e - self.b * self.d;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let (a, b, d, e) = (self.e / det, -self.b / det, -self.d / det, self.a / det);
        Some(Self {
            a,
            b,
            c: -(a * self.c + b * self.f),
            d,
            e,
            f: -(d * self.c + e * self.f),
        })
    }
}

/// The transform from pixel corners to model coordinates a GeoTIFF declares, from a full
/// transformation matrix where it has one, and from a tiepoint and a pixel scale otherwise.
fn placement(decoder: &mut Decoder<Box<dyn Source>>) -> Result<Affine> {
    if let Some(matrix) = decoder.find_tag(Tag::ModelTransformationTag)? {
        let m = matrix.into_f64_vec()?;
        if m.len() < 8 {
            return Err(Error::NotGeoreferenced);
        }
        return Ok(Affine {
            a: m[0],
            b: m[1],
            c: m[3],
            d: m[4],
            e: m[5],
            f: m[7],
        });
    }
    let (Some(tiepoints), Some(scale)) = (
        decoder.find_tag(Tag::ModelTiepointTag)?,
        decoder.find_tag(Tag::ModelPixelScaleTag)?,
    ) else {
        return Err(Error::NotGeoreferenced);
    };
    let tiepoints = tiepoints.into_f64_vec()?;
    let scale = scale.into_f64_vec()?;
    if tiepoints.len() < 6 || scale.len() < 2 {
        return Err(Error::NotGeoreferenced);
    }
    // Pixel (i, j) sits at model (x, y); rows run down the file and north is up.
    let [i, j, _, x, y, _] = tiepoints[..6].try_into().expect("six values");
    Ok(Affine {
        a: scale[0],
        b: 0.0,
        c: x - i * scale[0],
        d: 0.0,
        e: -scale[1],
        f: y + j * scale[1],
    })
}

/// The GeoTIFF keys that say what the model coordinates are.
///
/// Keys live in a directory of shorts: a header of four, then four per key -- the key, the
/// tag its value is in (zero when the value is the fourth short itself), the count and the
/// value or offset. Only keys whose value is a single short matter here.
#[derive(Default)]
struct GeoKeys {
    model: Option<u16>,
    raster: Option<u16>,
    geographic: Option<u16>,
    projected: Option<u16>,
}

const GT_MODEL_TYPE: u16 = 1024;
const GT_RASTER_TYPE: u16 = 1025;
const GEOGRAPHIC_TYPE: u16 = 2048;
const PROJECTED_CS_TYPE: u16 = 3072;

const MODEL_PROJECTED: u16 = 1;
const MODEL_GEOGRAPHIC: u16 = 2;
const RASTER_PIXEL_IS_POINT: u16 = 2;

impl GeoKeys {
    fn read(decoder: &mut Decoder<Box<dyn Source>>) -> Result<Self> {
        let mut keys = GeoKeys::default();
        let Some(directory) = decoder.find_tag(Tag::GeoKeyDirectoryTag)? else {
            return Ok(keys);
        };
        let directory = directory.into_u16_vec()?;
        for &[key, location, _, value] in directory.as_chunks::<4>().0.iter().skip(1) {
            if location != 0 {
                continue;
            }
            match key {
                GT_MODEL_TYPE => keys.model = Some(value),
                GT_RASTER_TYPE => keys.raster = Some(value),
                GEOGRAPHIC_TYPE => keys.geographic = Some(value),
                PROJECTED_CS_TYPE => keys.projected = Some(value),
                _ => {}
            }
        }
        Ok(keys)
    }

    fn crs(&self) -> Result<Crs> {
        match self.model {
            Some(MODEL_PROJECTED) => match self.projected {
                Some(code) if WEB_MERCATOR_CODES.contains(&code) => Ok(Crs::WebMercator),
                Some(code) => Err(Error::UnsupportedCrs(code)),
                None => Err(Error::UnknownCrs),
            },
            Some(MODEL_GEOGRAPHIC) => match self.geographic {
                Some(code) if GEOGRAPHIC_CODES.contains(&code) => Ok(Crs::Geographic),
                Some(code) => Err(Error::UnsupportedCrs(code)),
                None => Err(Error::UnknownCrs),
            },
            _ => Err(Error::UnknownCrs),
        }
    }

    /// Whether the placement refers to the centre of the first pixel rather than its corner.
    fn pixel_is_point(&self) -> bool {
        self.raster == Some(RASTER_PIXEL_IS_POINT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_reproduces_a_line() {
        for x in [0.0, 0.25, 0.5, 0.9, 1.0] {
            assert!((cubic([1.0, 3.0, 5.0, 7.0], x) - (3.0 + 2.0 * x)).abs() < 1e-12);
        }
    }

    #[test]
    fn affine_inverts() {
        let affine = Affine {
            a: 0.5,
            b: 0.1,
            c: 10.0,
            d: -0.2,
            e: -0.5,
            f: 20.0,
        };
        let inverse = affine.invert().unwrap();
        let p = Coord { x: 3.0, y: 7.0 };
        let back = inverse.apply(affine.apply(p));
        assert!((back.x - p.x).abs() < 1e-12 && (back.y - p.y).abs() < 1e-12);
        assert!(
            Affine {
                a: 0.0,
                b: 0.0,
                c: 0.0,
                d: 0.0,
                e: 0.0,
                f: 0.0
            }
            .invert()
            .is_none()
        );
    }

    #[test]
    fn a_shift_moves_the_origin() {
        let affine = Affine {
            a: 2.0,
            b: 0.0,
            c: 100.0,
            d: 0.0,
            e: -2.0,
            f: 50.0,
        };
        let shifted = affine.compose_shift(-0.5, -0.5);
        let origin = shifted.apply(Coord { x: 0.5, y: 0.5 });
        assert_eq!(origin, Coord { x: 100.0, y: 50.0 });
    }
}
