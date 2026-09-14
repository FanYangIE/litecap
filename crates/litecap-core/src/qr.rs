//! QR codes, as a grid of black and white squares.
//!
//! Only the encoding is borrowed. `qrcode` is pure, safe Rust with no
//! dependencies of its own — Reed–Solomon coding and mask selection are not
//! worth hand-rolling, and a QR that only some scanners can read is worse than
//! no QR at all. The drawing stays here, in code, like every other picture
//! LiteCap makes.

/// A square grid: `size` × `size` modules, true where the module is dark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    pub size: usize,
    modules: Vec<bool>,
}

impl Grid {
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        if x >= self.size || y >= self.size {
            return false;
        }
        self.modules[y * self.size + x]
    }

    /// The quiet zone the standard requires, in modules. Without it, scanners
    /// that find the code against a busy background often will not lock on.
    pub const QUIET: usize = 4;

    /// Side of the whole symbol including its quiet zone, in modules.
    pub fn size_with_quiet(&self) -> usize {
        self.size + Self::QUIET * 2
    }
}

/// Encode `text`, or `None` if it does not fit in any QR version.
///
/// Medium error correction: enough to survive a phone camera at an angle,
/// without inflating a URL that is already short into a dense symbol.
pub fn encode(text: &str) -> Option<Grid> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M).ok()?;
    let size = code.width();
    let modules = code
        .into_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    Some(Grid { size, modules })
}

/// Render the grid to a square image: black modules on white, `scale` pixels
/// per module, including the quiet zone.
///
/// White rather than transparent, and never inverted: a scanner reads dark on
/// light, and a code that inverts with the system theme is a code that stops
/// working at night.
pub fn render(grid: &Grid, scale: u32) -> crate::image::Bgra8 {
    let scale = scale.max(1);
    let side = grid.size_with_quiet() as u32 * scale;
    let mut pixels = vec![0xFFu8; (side * side * 4) as usize];
    for y in 0..grid.size {
        for x in 0..grid.size {
            if !grid.is_dark(x, y) {
                continue;
            }
            let px = (x + Grid::QUIET) as u32 * scale;
            let py = (y + Grid::QUIET) as u32 * scale;
            for dy in 0..scale {
                for dx in 0..scale {
                    let o = (((py + dy) * side + px + dx) * 4) as usize;
                    pixels[o] = 0x00;
                    pixels[o + 1] = 0x00;
                    pixels[o + 2] = 0x00;
                    pixels[o + 3] = 0xFF;
                }
            }
        }
    }
    crate::image::Bgra8::from_raw(side, side, pixels).expect("the grid is square and non-empty")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_encodes_to_a_square_grid() {
        let grid = encode("http://192.168.1.23:54321/s/ABCDEFGHIJKLMNOPQRSTUV").unwrap();
        // Whatever version it picks, the grid must be square and consistent.
        assert_eq!(grid.modules.len(), grid.size * grid.size);
        assert!(grid.size >= 21 && grid.size % 4 == 1, "{}", grid.size);
        assert_eq!(grid.size_with_quiet(), grid.size + 8);
    }

    /// The three finder patterns are the corners a scanner looks for: a 7×7
    /// ring with a 3×3 solid centre. If these are wrong, nothing scans.
    #[test]
    fn the_finder_patterns_are_where_a_scanner_expects_them() {
        let grid = encode("hello").unwrap();
        let last = grid.size - 7;
        for (ox, oy) in [(0, 0), (last, 0), (0, last)] {
            for i in 0..7 {
                assert!(grid.is_dark(ox + i, oy), "top edge at {ox},{oy}");
                assert!(grid.is_dark(ox + i, oy + 6), "bottom edge at {ox},{oy}");
                assert!(grid.is_dark(ox, oy + i), "left edge at {ox},{oy}");
                assert!(grid.is_dark(ox + 6, oy + i), "right edge at {ox},{oy}");
            }
            assert!(!grid.is_dark(ox + 1, oy + 1), "inner ring at {ox},{oy}");
            assert!(grid.is_dark(ox + 3, oy + 3), "centre at {ox},{oy}");
        }
        // The fourth corner is never a finder pattern.
        assert!(!grid.is_dark(grid.size - 1, grid.size - 1));
    }

    #[test]
    fn reading_outside_the_grid_is_light_rather_than_a_panic() {
        let grid = encode("x").unwrap();
        assert!(!grid.is_dark(grid.size, 0));
        assert!(!grid.is_dark(0, grid.size));
    }

    #[test]
    fn rendering_is_black_on_white_with_a_quiet_zone() {
        let grid = encode("hello").unwrap();
        let scale = 4;
        let image = render(&grid, scale);
        assert_eq!(image.width(), grid.size_with_quiet() as u32 * scale);
        assert_eq!(image.width(), image.height());

        // The quiet zone is white all the way round.
        let last = image.width() - 1;
        for (x, y) in [(0, 0), (last, 0), (0, last), (last, last)] {
            assert_eq!(image.pixel(x, y), Some([0xFF, 0xFF, 0xFF, 0xFF]));
        }
        // The top-left finder pattern's corner is dark, and opaque.
        let inset = Grid::QUIET as u32 * scale;
        assert_eq!(image.pixel(inset, inset), Some([0x00, 0x00, 0x00, 0xFF]));
    }

    #[test]
    fn text_too_long_for_any_version_is_refused() {
        assert!(encode(&"x".repeat(10_000)).is_none());
    }
}
