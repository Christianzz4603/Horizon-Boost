//! The map camera: pan, zoom about a point, and screen/world conversion.
//!
//! The map is north-up: +X is right and +Z (south) is down the screen.

use crate::coords::{ChunkPos, RegionPos};

/// Smallest zoom: 1/64 pixel per block, so one pixel covers 64x64 blocks.
pub const MIN_SCALE: f64 = 1.0 / 64.0;
/// Largest zoom: 32 pixels per block.
pub const MAX_SCALE: f64 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    /// World position (blocks) shown at the centre of the screen.
    pub center_x: f64,
    pub center_z: f64,
    /// Pixels per block, within `MIN_SCALE..=MAX_SCALE`.
    scale: f64,
    pub width: u32,
    pub height: u32,
}

impl Viewport {
    pub fn new(center_x: f64, center_z: f64, scale: f64, width: u32, height: u32) -> Self {
        Self {
            center_x: finite_or(center_x, 0.0),
            center_z: finite_or(center_z, 0.0),
            scale: clamp_scale(scale),
            width,
            height,
        }
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// Screen position in pixels of a world position in blocks.
    pub fn world_to_screen(&self, x: f64, z: f64) -> (f64, f64) {
        (
            (x - self.center_x) * self.scale + f64::from(self.width) / 2.0,
            (z - self.center_z) * self.scale + f64::from(self.height) / 2.0,
        )
    }

    /// World position in blocks under a screen pixel.
    pub fn screen_to_world(&self, px: f64, py: f64) -> (f64, f64) {
        (
            (px - f64::from(self.width) / 2.0) / self.scale + self.center_x,
            (py - f64::from(self.height) / 2.0) / self.scale + self.center_z,
        )
    }

    /// Drags the map by a pixel delta (the world moves with the cursor).
    pub fn pan_pixels(&mut self, dx: f64, dy: f64) {
        self.center_x = finite_or(self.center_x - dx / self.scale, self.center_x);
        self.center_z = finite_or(self.center_z - dy / self.scale, self.center_z);
    }

    /// Multiplies the scale by `factor`, keeping the world point under pixel
    /// `(px, py)` fixed, as a scroll wheel over the cursor does.
    pub fn zoom_at(&mut self, factor: f64, px: f64, py: f64) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let (wx, wz) = self.screen_to_world(px, py);
        self.scale = clamp_scale(self.scale * factor);
        let (nx, nz) = self.screen_to_world(px, py);
        self.center_x += wx - nx;
        self.center_z += wz - nz;
    }

    /// Block bounds of the visible area: `(min_x, min_z, max_x, max_z)`.
    pub fn block_bounds(&self) -> (f64, f64, f64, f64) {
        let (x0, z0) = self.screen_to_world(0.0, 0.0);
        let (x1, z1) = self.screen_to_world(f64::from(self.width), f64::from(self.height));
        (x0, z0, x1, z1)
    }

    /// Visible regions, nearest the centre first, at most `limit` of them.
    /// A 4K screen at the smallest scale spans over a hundred thousand
    /// regions; the limit keeps the scan, and a caller that loads them,
    /// bounded.
    pub fn visible_regions(&self, limit: usize) -> Vec<RegionPos> {
        let (x0, z0, x1, z1) = self.block_bounds();
        let lo = ChunkPos::from_block(floor_i32(x0), floor_i32(z0)).region();
        let hi = ChunkPos::from_block(floor_i32(x1), floor_i32(z1)).region();
        let (cx, cz) = (self.center_x / 512.0 - 0.5, self.center_z / 512.0 - 0.5);
        // The `limit` nearest regions lie within a disc of area `limit`, so
        // within this radius of the centre; scanning only that square keeps
        // the work bounded however far the view is zoomed out.
        let reach = (limit as f64).sqrt().ceil().min(1.0e6) as i32;
        let centre =
            ChunkPos::from_block(floor_i32(self.center_x), floor_i32(self.center_z)).region();
        let (x_lo, x_hi) = (
            lo.x.max(centre.x.saturating_sub(reach)),
            hi.x.min(centre.x.saturating_add(reach)),
        );
        let (z_lo, z_hi) = (
            lo.z.max(centre.z.saturating_sub(reach)),
            hi.z.min(centre.z.saturating_add(reach)),
        );
        let mut out = Vec::new();
        for z in z_lo..=z_hi {
            for x in x_lo..=x_hi {
                out.push(RegionPos::new(x, z));
            }
        }
        out.sort_by(|a, b| {
            let d = |r: &RegionPos| (f64::from(r.x) - cx).powi(2) + (f64::from(r.z) - cz).powi(2);
            d(a).total_cmp(&d(b))
        });
        out.truncate(limit);
        out
    }
}

fn finite_or(v: f64, fallback: f64) -> f64 {
    if v.is_finite() { v } else { fallback }
}

fn clamp_scale(s: f64) -> f64 {
    if s.is_nan() {
        1.0
    } else {
        s.clamp(MIN_SCALE, MAX_SCALE)
    }
}

fn floor_i32(v: f64) -> i32 {
    v.floor()
        .clamp(f64::from(i32::MIN / 2), f64::from(i32::MAX / 2)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> Viewport {
        Viewport::new(100.0, -50.0, 2.0, 800, 600)
    }

    #[test]
    fn the_centre_maps_to_the_middle_of_the_screen() {
        let v = view();
        assert_eq!(v.world_to_screen(100.0, -50.0), (400.0, 300.0));
        assert_eq!(v.screen_to_world(400.0, 300.0), (100.0, -50.0));
    }

    #[test]
    fn conversions_round_trip() {
        let v = view();
        for (x, z) in [(0.0, 0.0), (-512.5, 77.25), (9000.0, -9000.0)] {
            let (px, py) = v.world_to_screen(x, z);
            let (bx, bz) = v.screen_to_world(px, py);
            assert!((bx - x).abs() < 1e-9 && (bz - z).abs() < 1e-9);
        }
    }

    #[test]
    fn south_is_down_the_screen() {
        let v = view();
        assert!(v.world_to_screen(100.0, 0.0).1 > v.world_to_screen(100.0, -100.0).1);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let mut v = view();
        let before = v.screen_to_world(123.0, 456.0);
        v.zoom_at(1.5, 123.0, 456.0);
        let after = v.screen_to_world(123.0, 456.0);
        assert!((before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9);
        assert_eq!(v.scale(), 3.0);
    }

    #[test]
    fn zoom_is_clamped_and_ignores_nonsense() {
        let mut v = view();
        v.zoom_at(1e9, 0.0, 0.0);
        assert_eq!(v.scale(), MAX_SCALE);
        v.zoom_at(1e-12, 0.0, 0.0);
        assert_eq!(v.scale(), MIN_SCALE);
        let snapshot = v;
        v.zoom_at(f64::NAN, 1.0, 1.0);
        v.zoom_at(-2.0, 1.0, 1.0);
        v.zoom_at(0.0, 1.0, 1.0);
        assert_eq!(v, snapshot);
        assert_eq!(
            Viewport::new(f64::NAN, f64::INFINITY, f64::NAN, 1, 1).scale(),
            1.0
        );
    }

    #[test]
    fn panning_moves_the_world_with_the_cursor() {
        let mut v = view();
        let anchor = v.screen_to_world(200.0, 200.0);
        v.pan_pixels(30.0, -10.0);
        let (px, py) = v.world_to_screen(anchor.0, anchor.1);
        assert!((px - 230.0).abs() < 1e-9 && (py - 190.0).abs() < 1e-9);
    }

    #[test]
    fn visible_regions_cover_the_screen_nearest_first_and_respect_the_limit() {
        let v = Viewport::new(0.0, 0.0, 1.0, 1024, 1024);
        let all = v.visible_regions(usize::MAX);
        assert!(all.contains(&RegionPos::new(-1, -1)) && all.contains(&RegionPos::new(0, 0)));
        assert!(all.len() <= 9);
        let three = v.visible_regions(3);
        assert_eq!(three.len(), 3);
        assert_eq!(three[..], all[..3]);
        let (cx, cz) = (v.center_x, v.center_z);
        let first = three[0];
        let d = |r: RegionPos| {
            ((f64::from(r.x) + 0.5) * 512.0 - cx).hypot((f64::from(r.z) + 0.5) * 512.0 - cz)
        };
        assert!(all.iter().all(|&r| d(first) <= d(r) + 1e-9));
    }
}
