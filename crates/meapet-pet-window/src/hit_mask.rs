//! Pixel-alpha hit-test mask, pet interaction zones, and YX-banded rectangle decomposition.
//!
//! Used by:
//! - Windows: O(1) per-pixel lookup inside `WM_NCHITTEST` (`alpha > threshold` => `HTCLIENT`,
//!   `alpha <= threshold` => `HTTRANSPARENT`).
//! - Linux X11: [`AlphaHitMask::to_rects`] feeds `XShapeCombineRectangles(ShapeInput, YXBanded)`.
//! - Linux Wayland: [`AlphaHitMask::to_rects`] represents the clickable `wl_region` silhouette.

use serde::Serialize;

/// Default alpha threshold: pixels with `alpha > 16` capture pointer input;
/// pixels with `alpha <= 16` click through.
pub const DEFAULT_ALPHA_THRESHOLD: u8 = 16;

/// Axis-aligned integer rectangle in window client coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct HitRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl HitRect {
    #[inline]
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x
            && y >= self.y
            && x < self.x.saturating_add(self.width as i32)
            && y < self.y.saturating_add(self.height as i32)
    }
}

/// Representative transparent and opaque client-space sample points for live hit-test checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SamplePoints {
    pub transparent: Option<(i32, i32)>,
    pub opaque: Option<(i32, i32)>,
}

/// Logical pet touch/interaction zone (matches legacy MeaPet `upper` / `lower_left` / `lower_right`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionZone {
    Upper,
    LowerLeft,
    LowerRight,
}

impl InteractionZone {
    pub const fn as_str(self) -> &'static str {
        match self {
            InteractionZone::Upper => "upper",
            InteractionZone::LowerLeft => "lower_left",
            InteractionZone::LowerRight => "lower_right",
        }
    }
}

/// Compact 1-bit-per-pixel hit-test mask derived from a sprite's alpha channel.
#[derive(Clone, Debug)]
pub struct AlphaHitMask {
    width: u32,
    height: u32,
    threshold: u8,
    bits: Vec<u8>,
    opaque_count: usize,
    opaque_bounds: Option<HitRect>,
}

impl AlphaHitMask {
    /// Builds a hit-test mask from a 4-byte-per-pixel buffer where byte 3 of each pixel is alpha
    /// (works for both RGBA and BGRA layouts).
    pub fn from_rgba(pixels: &[u8], width: u32, height: u32, threshold: u8) -> Self {
        let total = (width as usize) * (height as usize);
        assert_eq!(
            pixels.len(),
            total * 4,
            "AlphaHitMask::from_rgba: pixel buffer length mismatch"
        );

        let mut bits = vec![0u8; total.div_ceil(8)];
        let mut opaque_count = 0usize;
        let mut min_x = u32::MAX;
        let mut min_y = u32::MAX;
        let mut max_x = 0u32;
        let mut max_y = 0u32;

        for y in 0..height {
            let row_base = (y as usize) * (width as usize);
            for x in 0..width {
                let idx = row_base + (x as usize);
                let alpha = pixels[idx * 4 + 3];
                if alpha > threshold {
                    bits[idx >> 3] |= 1u8 << (idx & 7);
                    opaque_count += 1;
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }

        let opaque_bounds = if opaque_count > 0 {
            Some(HitRect {
                x: min_x as i32,
                y: min_y as i32,
                width: max_x - min_x + 1,
                height: max_y - min_y + 1,
            })
        } else {
            None
        };

        Self {
            width,
            height,
            threshold,
            bits,
            opaque_count,
            opaque_bounds,
        }
    }

    #[inline]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[inline]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[inline]
    pub const fn threshold(&self) -> u8 {
        self.threshold
    }

    #[inline]
    pub const fn opaque_count(&self) -> usize {
        self.opaque_count
    }

    #[inline]
    pub const fn opaque_bounds(&self) -> Option<HitRect> {
        self.opaque_bounds
    }

    /// Returns `true` if `(x, y)` is inside the frame and has `alpha > threshold`.
    #[inline]
    pub fn is_opaque(&self, x: i32, y: i32) -> bool {
        if x < 0 || y < 0 {
            return false;
        }
        let ux = x as u32;
        let uy = y as u32;
        if ux >= self.width || uy >= self.height {
            return false;
        }
        let idx = (uy as usize) * (self.width as usize) + (ux as usize);
        (self.bits[idx >> 3] & (1u8 << (idx & 7))) != 0
    }

    /// Classifies a client point into `Upper` (head pat, top 45% of opaque bounds),
    /// `LowerLeft`, or `LowerRight`.
    pub fn classify_zone(&self, x: i32, y: i32) -> InteractionZone {
        let bounds = self.opaque_bounds.unwrap_or(HitRect {
            x: 0,
            y: 0,
            width: self.width.max(1),
            height: self.height.max(1),
        });
        let rel_y = (y - bounds.y).max(0) as f32 / (bounds.height.max(1) as f32);
        if rel_y < 0.45 {
            InteractionZone::Upper
        } else {
            let mid_x = bounds.x + (bounds.width as i32) / 2;
            if x < mid_x {
                InteractionZone::LowerLeft
            } else {
                InteractionZone::LowerRight
            }
        }
    }

    /// Finds one representative transparent pixel and one representative opaque pixel
    /// for live window hit-test self-checks.
    pub fn sample_points(&self) -> SamplePoints {
        SamplePoints {
            transparent: self.find_transparent_sample(),
            opaque: self.find_opaque_sample(),
        }
    }

    fn find_transparent_sample(&self) -> Option<(i32, i32)> {
        // Prefer corners first since sprites almost always have transparent margins there.
        let corners = [
            (0, 0),
            (self.width.saturating_sub(1) as i32, 0),
            (0, self.height.saturating_sub(1) as i32),
            (
                self.width.saturating_sub(1) as i32,
                self.height.saturating_sub(1) as i32,
            ),
        ];
        for (x, y) in corners {
            if self.width > 0 && self.height > 0 && !self.is_opaque(x, y) {
                return Some((x, y));
            }
        }
        for y in 0..self.height as i32 {
            for x in 0..self.width as i32 {
                if !self.is_opaque(x, y) {
                    return Some((x, y));
                }
            }
        }
        None
    }

    fn find_opaque_sample(&self) -> Option<(i32, i32)> {
        let bounds = self.opaque_bounds?;
        let cx = bounds.x + (bounds.width as i32) / 2;
        let cy = bounds.y + (bounds.height as i32) / 2;
        if self.is_opaque(cx, cy) {
            return Some((cx, cy));
        }
        // Spiral/scan nearest opaque pixel to bounding-box center.
        let mut best: Option<(i64, (i32, i32))> = None;
        for y in bounds.y..(bounds.y + bounds.height as i32) {
            for x in bounds.x..(bounds.x + bounds.width as i32) {
                if self.is_opaque(x, y) {
                    let dx = i64::from(x - cx);
                    let dy = i64::from(y - cy);
                    let dist2 = dx * dx + dy * dy;
                    if best.is_none_or(|(b, _)| dist2 < b) {
                        best = Some((dist2, (x, y)));
                    }
                }
            }
        }
        best.map(|(_, pt)| pt)
    }

    /// Decomposes the opaque silhouette into YX-banded rectangles by horizontal run-length
    /// encoding and vertical coalescing of identical scanline bands.
    ///
    /// Suitable directly for X11 `XShapeCombineRectangles(..., YXBanded)` and Wayland `wl_region`.
    pub fn to_rects(&self) -> Vec<HitRect> {
        let mut rects: Vec<HitRect> = Vec::new();
        let mut prev_band: Vec<(i32, u32)> = Vec::new();
        let mut prev_band_start_idx: usize = 0;

        for y in 0..self.height as i32 {
            let mut row_runs: Vec<(i32, u32)> = Vec::new();
            let mut x = 0i32;
            let w = self.width as i32;
            while x < w {
                if !self.is_opaque(x, y) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < w && self.is_opaque(x, y) {
                    x += 1;
                }
                row_runs.push((start, (x - start) as u32));
            }

            if !row_runs.is_empty() && row_runs == prev_band {
                // Extend the previous band downward by 1 pixel to minimize rect count.
                for rect in &mut rects[prev_band_start_idx..] {
                    rect.height += 1;
                }
            } else {
                prev_band_start_idx = rects.len();
                for &(rx, rw) in &row_runs {
                    rects.push(HitRect {
                        x: rx,
                        y,
                        width: rw,
                        height: 1,
                    });
                }
                prev_band = row_runs;
            }
        }

        rects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_alpha_grid(width: u32, height: u32, alphas: &[u8]) -> Vec<u8> {
        assert_eq!(alphas.len(), (width * height) as usize);
        let mut rgba = Vec::with_capacity(alphas.len() * 4);
        for &a in alphas {
            rgba.extend_from_slice(&[255, 255, 255, a]);
        }
        rgba
    }

    #[test]
    fn hit_mask_respects_threshold_and_out_of_bounds() {
        // 4x2 grid with alphas spanning around threshold=16
        let rgba = make_alpha_grid(4, 2, &[0, 16, 17, 255, 1, 15, 18, 200]);
        let mask = AlphaHitMask::from_rgba(&rgba, 4, 2, 16);

        assert!(!mask.is_opaque(0, 0)); // 0 <= 16
        assert!(!mask.is_opaque(1, 0)); // 16 <= 16
        assert!(mask.is_opaque(2, 0)); // 17 > 16
        assert!(mask.is_opaque(3, 0)); // 255 > 16
        assert!(!mask.is_opaque(0, 1)); // 1 <= 16
        assert!(!mask.is_opaque(1, 1)); // 15 <= 16
        assert!(mask.is_opaque(2, 1)); // 18 > 16
        assert!(mask.is_opaque(3, 1)); // 200 > 16

        // Out-of-bounds must always be transparent (click-through)
        assert!(!mask.is_opaque(-1, 0));
        assert!(!mask.is_opaque(0, -1));
        assert!(!mask.is_opaque(4, 0));
        assert!(!mask.is_opaque(0, 2));
        assert_eq!(mask.opaque_count(), 4);
        assert_eq!(
            mask.opaque_bounds(),
            Some(HitRect {
                x: 2,
                y: 0,
                width: 2,
                height: 2,
            })
        );
    }

    #[test]
    fn to_rects_coalesces_vertical_bands_and_matches_mask_exact() {
        // 5x4 shape:
        // row 0: . X X . .
        // row 1: . X X . .
        // row 2: X . . X X
        // row 3: . . . . .
        let alphas = [
            0, 255, 255, 0, 0, //
            0, 255, 255, 0, 0, //
            255, 0, 0, 255, 255, //
            0, 0, 0, 0, 0,
        ];
        let rgba = make_alpha_grid(5, 4, &alphas);
        let mask = AlphaHitMask::from_rgba(&rgba, 5, 4, 16);
        let rects = mask.to_rects();

        // Rows 0..=1 should merge into a single 2x2 rect; row 2 has two rects.
        assert_eq!(
            rects,
            vec![
                HitRect {
                    x: 1,
                    y: 0,
                    width: 2,
                    height: 2
                },
                HitRect {
                    x: 0,
                    y: 2,
                    width: 1,
                    height: 1
                },
                HitRect {
                    x: 3,
                    y: 2,
                    width: 2,
                    height: 1
                },
            ]
        );

        // Exhaustive equivalence check for every pixel in the grid.
        for y in 0..4 {
            for x in 0..5 {
                let in_rects = rects.iter().any(|r| r.contains(x, y));
                assert_eq!(in_rects, mask.is_opaque(x, y), "mismatch at ({x}, {y})");
            }
        }
    }

    #[test]
    fn classify_zone_splits_opaque_bounds_into_head_and_lower_sides() {
        let mut alphas = vec![0u8; 100 * 100];
        // Opaque character occupies x=[20..80), y=[10..90) (width=60, height=80)
        for y in 10..90 {
            for x in 20..80 {
                alphas[y * 100 + x] = 255;
            }
        }
        let rgba = make_alpha_grid(100, 100, &alphas);
        let mask = AlphaHitMask::from_rgba(&rgba, 100, 100, 16);

        // Head (top 45% of y=[10..90) => y < 46)
        assert_eq!(mask.classify_zone(50, 25), InteractionZone::Upper);
        // Lower-left (x < 50, y >= 46)
        assert_eq!(mask.classify_zone(35, 70), InteractionZone::LowerLeft);
        // Lower-right (x >= 50, y >= 46)
        assert_eq!(mask.classify_zone(65, 70), InteractionZone::LowerRight);
    }

    #[test]
    fn sample_points_finds_valid_transparent_and_opaque_pixels() {
        let mut alphas = vec![0u8; 10 * 10];
        alphas[5 * 10 + 5] = 255;
        let rgba = make_alpha_grid(10, 10, &alphas);
        let mask = AlphaHitMask::from_rgba(&rgba, 10, 10, 16);

        let samples = mask.sample_points();
        let (tx, ty) = samples.transparent.expect("transparent point");
        let (ox, oy) = samples.opaque.expect("opaque point");
        assert!(!mask.is_opaque(tx, ty));
        assert!(mask.is_opaque(ox, oy));
        assert_eq!((ox, oy), (5, 5));
    }
}
