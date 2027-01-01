//! The pixel encodings terrain tiles are published in.

use crate::Grid;

/// How a terrain tile packs an elevation into the three colour bands of a pixel.
///
/// Both encodings spread an elevation over red, green and blue so that an ordinary image
/// codec carries it losslessly; they differ in the datum and the unit. Neither is sniffed
/// from a tile -- an archive states what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// Decimetres above a datum 10 000 metres below sea level, the Mapbox convention:
    /// `elevation = (r * 65536 + g * 256 + b) / 10 - 10000`.
    TerrainRgb,
    /// Metres above a datum 32 768 metres below sea level, with the whole metres spread over
    /// red and green and the fraction of a metre in blue, the Mapzen convention:
    /// `elevation = r * 256 + g + b / 256 - 32768`.
    Terrarium,
}

/// Terrain-RGB stores decimetres above a datum 10 000 metres below sea level.
const RGB_UNITS_PER_METRE: f64 = 10.0;
const RGB_OFFSET: f64 = 10_000.0;

/// Terrarium stores metres above a datum 32 768 metres below sea level.
const TERRARIUM_OFFSET: f64 = 32_768.0;

impl Encoding {
    /// The elevation a pixel stands for, in metres.
    #[must_use]
    pub fn decode(self, [r, g, b]: [u8; 3]) -> f64 {
        let (r, g, b) = (f64::from(r), f64::from(g), f64::from(b));
        match self {
            Encoding::TerrainRgb => {
                (r * 65_536.0 + g * 256.0 + b) / RGB_UNITS_PER_METRE - RGB_OFFSET
            }
            Encoding::Terrarium => r * 256.0 + g + b / 256.0 - TERRARIUM_OFFSET,
        }
    }

    /// The pixel that stands for an elevation, in metres.
    ///
    /// Rounds towards zero to the resolution of the encoding, and wraps an elevation
    /// outside the range it can hold, as the original encoders do.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the encodings are defined by these truncations"
    )]
    pub fn encode(self, elevation: f64) -> [u8; 3] {
        match self {
            Encoding::TerrainRgb => {
                let value = ((elevation + RGB_OFFSET) * RGB_UNITS_PER_METRE) as i64 as u32;
                let [_, r, g, b] = value.to_be_bytes();
                [r, g, b]
            }
            Encoding::Terrarium => {
                let value = elevation + TERRARIUM_OFFSET;
                let metres = value.trunc();
                let fraction = ((value - metres) * 256.0) as u8;
                let [_, _, r, g] = (metres as i64 as u32).to_be_bytes();
                [r, g, fraction]
            }
        }
    }

    /// Decodes the pixels of a tile, in row-major order, into a grid of elevations.
    ///
    /// # Panics
    ///
    /// If there are not exactly `width * height` pixels.
    pub fn decode_grid(
        self,
        width: usize,
        height: usize,
        pixels: impl IntoIterator<Item = [u8; 3]>,
    ) -> Grid {
        Grid::from_vec(
            width,
            height,
            pixels.into_iter().map(|pixel| self.decode(pixel)).collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::float_cmp)]

    use super::*;

    #[test]
    fn terrain_rgb_round_trips() {
        for elevation in [-10_000.0, -433.5, 0.0, 12.3, 4478.0, 8848.9] {
            let pixel = Encoding::TerrainRgb.encode(elevation);
            assert!(
                (Encoding::TerrainRgb.decode(pixel) - elevation).abs() < 0.1,
                "{elevation}"
            );
        }
        assert_eq!(Encoding::TerrainRgb.decode([1, 134, 160]), 0.0);
    }

    #[test]
    fn terrarium_round_trips() {
        for elevation in [-10_000.0, -433.5, 0.0, 12.3, 4478.0, 8848.9] {
            let pixel = Encoding::Terrarium.encode(elevation);
            assert!(
                (Encoding::Terrarium.decode(pixel) - elevation).abs() < 1.0 / 256.0,
                "{elevation}"
            );
        }
        assert_eq!(Encoding::Terrarium.decode([128, 0, 0]), 0.0);
        assert_eq!(Encoding::Terrarium.encode(0.5), [128, 0, 128]);
    }

    #[test]
    fn decodes_a_grid() {
        let grid = Encoding::Terrarium.decode_grid(2, 1, [[128, 0, 0], [128, 1, 0]]);
        assert_eq!(grid.values(), [0.0, 1.0]);
    }
}
