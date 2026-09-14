//! A frozen picture of the desktop, one tile per monitor.
//!
//! Windows hands back a single buffer covering the whole virtual desktop, so a
//! crop there is a memcpy. macOS cannot: displays are laid out in *points*, and
//! a Retina display has twice as many pixels per point as the 1x monitor next
//! to it. There is no single uniform pixel grid to crop from.
//!
//! [`Frame`] is the shape that fits both. It holds one [`Tile`] per monitor,
//! each at that monitor's native pixel density, and [`Frame::crop`] is the only
//! place in LiteCap where desktop units are converted into pixels:
//!
//! * a selection inside one monitor is copied at that monitor's native
//!   resolution — a Retina capture stays a Retina capture;
//! * a selection spanning monitors of different densities is rendered at the
//!   highest density involved, so the sharp half is never thrown away to match
//!   the blurry one.

use crate::geom::{units_to_pixels, Point, Rect};
use crate::image::{Bgra8, BPP};

/// One monitor's pixels, at that monitor's native density.
#[derive(Debug)]
pub struct Tile {
    /// Where this tile sits on the virtual desktop, in desktop units.
    pub bounds: Rect,
    /// Captured pixels per desktop unit, in percent (100 = 1:1, 200 = Retina).
    pub pixel_scale_percent: u32,
    /// The pixels. Its size is `bounds` scaled by `pixel_scale_percent`.
    pub image: Bgra8,
}

impl Tile {
    /// A tile whose pixels map 1:1 onto desktop units.
    pub fn unscaled(bounds: Rect, image: Bgra8) -> Self {
        Self {
            bounds,
            pixel_scale_percent: 100,
            image,
        }
    }

    /// Desktop-unit rectangle mapped into this tile's own pixel grid.
    fn to_pixels(&self, region: Rect) -> Rect {
        let scale = self.effective_scale() as i64;
        let px = |v: i32| (v as i64 * scale / 100) as i32;
        Rect::new(
            px(region.x - self.bounds.x),
            px(region.y - self.bounds.y),
            px(region.width),
            px(region.height),
        )
    }

    fn effective_scale(&self) -> u32 {
        if self.pixel_scale_percent == 0 {
            100
        } else {
            self.pixel_scale_percent
        }
    }
}

/// The desktop as captured, ready to be cropped.
#[derive(Debug, Default)]
pub struct Frame {
    tiles: Vec<Tile>,
}

impl Frame {
    pub fn new(tiles: Vec<Tile>) -> Self {
        Self { tiles }
    }

    /// The whole-desktop-in-one-buffer case (Windows).
    pub fn single(bounds: Rect, image: Bgra8) -> Self {
        Self::new(vec![Tile::unscaled(bounds, image)])
    }

    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    /// The one and only tile, for backends that capture the whole desktop into
    /// a single buffer. `None` if the frame is empty or split across monitors.
    pub fn single_tile(&self) -> Option<&Tile> {
        match self.tiles.as_slice() {
            [only] => Some(only),
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// The tile a point falls on, if any.
    pub fn tile_at(&self, x: i32, y: i32) -> Option<&Tile> {
        self.tiles
            .iter()
            .find(|t| t.bounds.contains(crate::geom::Point::new(x, y)))
    }

    /// The colour at a desktop point, as BGRA.
    ///
    /// Used by the magnifier's readout. `None` when the point is on no
    /// monitor, which a stepped display arrangement makes possible.
    pub fn sample(&self, at: Point) -> Option<[u8; 4]> {
        let tile = self.tile_at(at.x, at.y)?;
        let scale = tile.effective_scale() as i64;
        let x = ((at.x - tile.bounds.x) as i64 * scale / 100) as u32;
        let y = ((at.y - tile.bounds.y) as i64 * scale / 100) as u32;
        tile.image.pixel(x, y)
    }

    /// Union of every tile, in desktop units.
    pub fn bounds(&self) -> Rect {
        self.tiles
            .iter()
            .fold(Rect::default(), |acc, t| acc.union(&t.bounds))
    }

    /// The pixel density a crop of `region` will be rendered at.
    ///
    /// The highest density of any monitor the region touches: mixing a Retina
    /// and a 1x display should not cost the Retina half its resolution.
    pub fn output_scale_for(&self, region: Rect) -> u32 {
        self.tiles
            .iter()
            .filter(|t| t.bounds.intersect(&region).is_some())
            .map(Tile::effective_scale)
            .max()
            .unwrap_or(100)
    }

    /// Cut `region` (desktop units) out of the frame.
    ///
    /// The result is exactly `region` scaled by [`Frame::output_scale_for`].
    /// Areas the region covers that no monitor occupies — the gaps a macOS
    /// display arrangement can leave — come back opaque black rather than
    /// shrinking the image or failing.
    ///
    /// Returns `None` only when the region touches no monitor at all.
    pub fn crop(&self, region: Rect) -> Option<Bgra8> {
        if region.is_empty() {
            return None;
        }
        let covering: Vec<&Tile> = self
            .tiles
            .iter()
            .filter(|t| t.bounds.intersect(&region).is_some())
            .collect();
        if covering.is_empty() {
            return None;
        }

        let out_scale = self.output_scale_for(region);
        let out_width = units_to_pixels(region.width, out_scale).max(1);
        let out_height = units_to_pixels(region.height, out_scale).max(1);
        let mut out = Bgra8::black(out_width, out_height).ok()?;

        for tile in covering {
            paint_tile(&mut out, region, out_scale, tile);
        }
        Some(out)
    }

    /// Best-effort scrub of every tile's pixels.
    pub fn wipe(&mut self) {
        for tile in &mut self.tiles {
            tile.image.wipe();
        }
        self.tiles.clear();
    }
}

/// Copy the part of `tile` that falls inside `region` into `out`.
fn paint_tile(out: &mut Bgra8, region: Rect, out_scale: u32, tile: &Tile) {
    let Some(overlap) = tile.bounds.intersect(&region) else {
        return;
    };
    let tile_scale = tile.effective_scale();

    // Destination window inside the output image.
    let dst = Rect::new(
        units_to_pixels(overlap.x - region.x, out_scale) as i32,
        units_to_pixels(overlap.y - region.y, out_scale) as i32,
        units_to_pixels(overlap.width, out_scale) as i32,
        units_to_pixels(overlap.height, out_scale) as i32,
    );
    let Some(dst) = dst.intersect(&Rect::new(0, 0, out.width() as i32, out.height() as i32)) else {
        return;
    };

    let src_origin = tile.to_pixels(overlap);
    let out_width = out.width() as usize;
    let tile_width = tile.image.width() as usize;
    let tile_height = tile.image.height() as usize;

    if tile_scale == out_scale {
        // Same density: whole rows move at once, byte for byte.
        let row_bytes = dst.width as usize * BPP;
        for row in 0..dst.height as usize {
            let sy = src_origin.y as usize + row;
            if sy >= tile_height {
                break;
            }
            let src_start = (sy * tile_width + src_origin.x as usize) * BPP;
            let dst_start = ((dst.y as usize + row) * out_width + dst.x as usize) * BPP;
            let available = (tile_width - src_origin.x.max(0) as usize) * BPP;
            let n = row_bytes.min(available);
            out.as_bytes_mut()[dst_start..dst_start + n]
                .copy_from_slice(&tile.image.as_bytes()[src_start..src_start + n]);
        }
        return;
    }

    // Different densities: nearest neighbour. The source coordinate is derived
    // from the *absolute* output coordinate in one expression, so no rounding
    // error can accumulate along a row, and the two scales never get mixed up
    // with a desktop-unit offset.
    //
    //   desktop = region.origin + out_pixel * 100 / out_scale
    //   source  = (desktop - tile.origin) * tile_scale / 100
    //
    // which folds into the integer form below.
    let denominator = 100i64 * out_scale as i64;
    let source_coord = |out_pixel: i64, region_origin: i32, tile_origin: i32| -> i64 {
        ((region_origin - tile_origin) as i64 * out_scale as i64 + out_pixel * 100)
            * tile_scale as i64
            / denominator
    };

    for row in 0..dst.height as usize {
        let sy = source_coord(dst.y as i64 + row as i64, region.y, tile.bounds.y)
            .clamp(0, tile_height as i64 - 1) as usize;
        for col in 0..dst.width as usize {
            let sx = source_coord(dst.x as i64 + col as i64, region.x, tile.bounds.x)
                .clamp(0, tile_width as i64 - 1) as usize;
            let src = (sy * tile_width + sx) * BPP;
            let dst_index = ((dst.y as usize + row) * out_width + dst.x as usize + col) * BPP;
            let pixel: [u8; BPP] = tile.image.as_bytes()[src..src + BPP].try_into().unwrap();
            out.as_bytes_mut()[dst_index..dst_index + BPP].copy_from_slice(&pixel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tile whose every pixel encodes its own coordinates, so a crop can be
    /// checked position by position.
    fn coded_tile(bounds: Rect, scale: u32, tag: u8) -> Tile {
        let w = units_to_pixels(bounds.width, scale);
        let h = units_to_pixels(bounds.height, scale);
        let mut pixels = Vec::with_capacity((w * h) as usize * BPP);
        for y in 0..h {
            for x in 0..w {
                pixels.extend_from_slice(&[x as u8, y as u8, tag, 0xFF]);
            }
        }
        Tile {
            bounds,
            pixel_scale_percent: scale,
            image: Bgra8::from_raw(w, h, pixels).unwrap(),
        }
    }

    #[test]
    fn a_single_unscaled_tile_crops_like_a_memcpy() {
        let frame = Frame::new(vec![coded_tile(Rect::new(0, 0, 100, 80), 100, 7)]);
        let out = frame.crop(Rect::new(10, 20, 30, 40)).unwrap();
        assert_eq!((out.width(), out.height()), (30, 40));
        assert_eq!(out.pixel(0, 0).unwrap(), [10, 20, 7, 0xFF]);
        assert_eq!(out.pixel(29, 39).unwrap(), [39, 59, 7, 0xFF]);
    }

    #[test]
    fn a_retina_tile_crops_at_native_resolution() {
        // 200 x 100 points backed by 400 x 200 pixels.
        let frame = Frame::new(vec![coded_tile(Rect::new(0, 0, 200, 100), 200, 3)]);
        let out = frame.crop(Rect::new(50, 25, 40, 20)).unwrap();
        // The selection is 40 x 20 points, so the image must be 80 x 40 pixels.
        assert_eq!((out.width(), out.height()), (80, 40));
        assert_eq!(out.pixel(0, 0).unwrap(), [100, 50, 3, 0xFF]);
        assert_eq!(out.pixel(79, 39).unwrap(), [179, 89, 3, 0xFF]);
    }

    #[test]
    fn negative_origins_crop_correctly() {
        // The classic second-monitor-to-the-left arrangement.
        let frame = Frame::new(vec![coded_tile(Rect::new(-160, -40, 160, 120), 100, 9)]);
        let out = frame.crop(Rect::new(-150, -30, 20, 10)).unwrap();
        assert_eq!((out.width(), out.height()), (20, 10));
        assert_eq!(out.pixel(0, 0).unwrap(), [10, 10, 9, 0xFF]);
    }

    #[test]
    fn a_selection_spanning_two_densities_uses_the_higher_one() {
        // Retina laptop at the origin, 1x external display to its right.
        let frame = Frame::new(vec![
            coded_tile(Rect::new(0, 0, 100, 100), 200, 1),
            coded_tile(Rect::new(100, 0, 100, 100), 100, 2),
        ]);
        let region = Rect::new(80, 0, 40, 10);
        assert_eq!(frame.output_scale_for(region), 200);

        let out = frame.crop(region).unwrap();
        assert_eq!((out.width(), out.height()), (80, 20));
        // Left half comes from the Retina tile at native resolution.
        assert_eq!(out.pixel(0, 0).unwrap(), [160, 0, 1, 0xFF]);
        assert_eq!(out.pixel(39, 0).unwrap(), [199, 0, 1, 0xFF]);
        // Right half comes from the 1x tile, doubled.
        assert_eq!(out.pixel(40, 0).unwrap()[2], 2);
        assert_eq!(out.pixel(40, 0).unwrap()[0], 0);
        assert_eq!(out.pixel(42, 0).unwrap()[0], 1);
        assert_eq!(out.pixel(79, 0).unwrap()[0], 19);
    }

    #[test]
    fn a_gap_between_displays_comes_back_black_not_broken() {
        // Two displays with a 20-unit gap, as a stepped macOS arrangement can
        // produce. The selection covers part of the gap.
        let frame = Frame::new(vec![
            coded_tile(Rect::new(0, 0, 40, 40), 100, 1),
            coded_tile(Rect::new(60, 0, 40, 40), 100, 2),
        ]);
        let out = frame.crop(Rect::new(30, 0, 40, 10)).unwrap();
        assert_eq!((out.width(), out.height()), (40, 10));
        assert_eq!(out.pixel(0, 0).unwrap()[2], 1); // first display
        assert_eq!(out.pixel(15, 0).unwrap(), [0, 0, 0, 0xFF]); // the gap
        assert_eq!(out.pixel(35, 0).unwrap()[2], 2); // second display
    }

    #[test]
    fn a_region_touching_no_monitor_yields_nothing() {
        let frame = Frame::new(vec![coded_tile(Rect::new(0, 0, 10, 10), 100, 1)]);
        assert!(frame.crop(Rect::new(500, 500, 10, 10)).is_none());
        assert!(frame.crop(Rect::new(0, 0, 0, 0)).is_none());
        assert!(Frame::default().crop(Rect::new(0, 0, 10, 10)).is_none());
    }

    #[test]
    fn bounds_is_the_union_of_every_tile() {
        let frame = Frame::new(vec![
            coded_tile(Rect::new(0, 0, 100, 100), 200, 1),
            coded_tile(Rect::new(-50, -20, 50, 60), 100, 2),
        ]);
        assert_eq!(frame.bounds(), Rect::new(-50, -20, 150, 120));
        assert_eq!(frame.tile_at(-10, 0).unwrap().pixel_scale_percent, 100);
        assert_eq!(frame.tile_at(10, 10).unwrap().pixel_scale_percent, 200);
        assert!(frame.tile_at(9999, 0).is_none());
    }

    #[test]
    fn sampling_reads_the_pixel_under_a_desktop_point() {
        // The coded tile writes its own coordinates into each pixel.
        let frame = Frame::new(vec![
            coded_tile(Rect::new(0, 0, 100, 100), 200, 5),
            coded_tile(Rect::new(-60, 0, 60, 100), 100, 9),
        ]);
        // Retina tile: desktop (10, 20) is pixel (20, 40).
        assert_eq!(frame.sample(Point::new(10, 20)), Some([20, 40, 5, 0xFF]));
        // 1x tile to the left: desktop (-50, 30) is pixel (10, 30).
        assert_eq!(frame.sample(Point::new(-50, 30)), Some([10, 30, 9, 0xFF]));
        // Off every monitor.
        assert_eq!(frame.sample(Point::new(9999, 0)), None);
    }

    #[test]
    fn wipe_clears_and_drops_every_tile() {
        let mut frame = Frame::new(vec![coded_tile(Rect::new(0, 0, 8, 8), 100, 1)]);
        frame.wipe();
        assert!(frame.is_empty());
        assert!(frame.crop(Rect::new(0, 0, 4, 4)).is_none());
    }
}
