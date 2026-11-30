//! Rasterizes the visible map into an RGBA buffer.
//!
//! Rendering samples one world column per output pixel, so its cost depends
//! on the window size and not on how far out the view is zoomed. It reads
//! only regions already resident in the cache; use
//! [`request_visible`] to load them, a few per frame.

use crate::coords::ChunkPos;
use crate::store::{RegionCache, RegionStorage};
use crate::tile::ChunkTile;
use crate::viewport::Viewport;

/// How much lighter or darker a column is drawn than its base colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shade {
    Dark,
    Normal,
    Light,
}

/// Turns a map colour id and shade into RGBA. The host supplies this from
/// the game's own colour table.
pub trait Palette {
    fn rgba(&self, color: u8, shade: Shade) -> [u8; 4];
}

impl<F: Fn(u8, Shade) -> [u8; 4]> Palette for F {
    fn rgba(&self, color: u8, shade: Shade) -> [u8; 4] {
        self(color, shade)
    }
}

/// Drawn where nothing is known.
pub const UNEXPLORED: [u8; 4] = [0, 0, 0, 0];

/// Loads up to `max_loads` of the visible regions that are not resident,
/// nearest the centre first. Returns how many it loaded. Calling this each
/// frame spreads disk reads over frames instead of stalling one.
pub fn request_visible<S: RegionStorage>(
    view: &Viewport,
    cache: &mut RegionCache<S>,
    max_regions: usize,
    max_loads: usize,
) -> usize {
    let mut loaded = 0;
    for pos in view.visible_regions(max_regions) {
        if cache.is_resident(pos) {
            // Keep the regions on screen recently used so they outlast
            // regions that scrolled away.
            cache.ensure(pos);
        } else if loaded < max_loads {
            cache.ensure(pos);
            loaded += 1;
        }
    }
    loaded
}

#[derive(Clone, Copy)]
struct Column {
    color: u8,
    height: i16,
    depth: u8,
}

/// Remembers the last chunk looked up, so a run of columns in one chunk
/// costs one cache lookup instead of one per column.
struct Row<'a, S: RegionStorage> {
    cache: &'a RegionCache<S>,
    chunk: Option<ChunkPos>,
    tile: Option<&'a ChunkTile>,
}

impl<'a, S: RegionStorage> Row<'a, S> {
    fn new(cache: &'a RegionCache<S>) -> Self {
        Self {
            cache,
            chunk: None,
            tile: None,
        }
    }

    fn column(&mut self, bx: i32, bz: i32) -> Option<Column> {
        let chunk = ChunkPos::from_block(bx, bz);
        if self.chunk != Some(chunk) {
            self.chunk = Some(chunk);
            self.tile = self.cache.tile(chunk);
        }
        let tile = self.tile?;
        let i = (bz.rem_euclid(16) * 16 + bx.rem_euclid(16)) as usize;
        (tile.color[i] != 0).then_some(Column {
            color: tile.color[i],
            height: tile.height[i],
            depth: tile.depth[i],
        })
    }
}

/// A column's shade from its height against the block to its north, or from
/// its fluid depth when under water. This is the map's own simple scheme,
/// not a copy of any particular game's shading.
fn shade_of(col: Column, north: Option<Column>) -> Shade {
    if col.depth > 0 {
        return match col.depth {
            0..=4 => Shade::Light,
            5..=8 => Shade::Normal,
            _ => Shade::Dark,
        };
    }
    match north.map(|n| col.height.cmp(&n.height)) {
        Some(std::cmp::Ordering::Greater) => Shade::Light,
        Some(std::cmp::Ordering::Less) => Shade::Dark,
        _ => Shade::Normal,
    }
}

/// Draws the view into `out`, `width * height * 4` bytes of RGBA, row by
/// row from the top left. Returns false (and draws nothing) when `out` has
/// the wrong length.
pub fn render<S: RegionStorage>(
    view: &Viewport,
    cache: &RegionCache<S>,
    palette: &dyn Palette,
    out: &mut [u8],
) -> bool {
    let (w, h) = (view.width as usize, view.height as usize);
    if out.len() != w * h * 4 {
        return false;
    }
    // Block column under each pixel column, computed once per frame.
    let xs: Vec<i32> = (0..w)
        .map(|px| view.screen_to_world(px as f64 + 0.5, 0.0).0.floor() as i32)
        .collect();
    let mut here = Row::new(cache);
    let mut north = Row::new(cache);
    for py in 0..h {
        let bz = view.screen_to_world(0.0, py as f64 + 0.5).1.floor() as i32;
        for (px, &bx) in xs.iter().enumerate() {
            let rgba = match here.column(bx, bz) {
                Some(col) => palette.rgba(col.color, shade_of(col, north.column(bx, bz - 1))),
                None => UNEXPLORED,
            };
            out[(py * w + px) * 4..][..4].copy_from_slice(&rgba);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemStorage;
    use crate::tile::Layer;

    fn pal(color: u8, shade: Shade) -> [u8; 4] {
        let base = color * 10;
        let s = match shade {
            Shade::Dark => 0,
            Shade::Normal => 1,
            Shade::Light => 2,
        };
        [base, s, 0, 255]
    }

    fn cache_with(tiles: &[(ChunkPos, ChunkTile)]) -> RegionCache<MemStorage> {
        let mut c = RegionCache::new(MemStorage::default(), "d", Layer::Surface, 1 << 30);
        for (p, t) in tiles {
            c.put_tile(*p, t.clone());
        }
        c
    }

    fn flat(color: u8) -> ChunkTile {
        let mut t = ChunkTile::default();
        t.color.fill(color);
        t.height.fill(64);
        t
    }

    #[test]
    fn unexplored_areas_are_transparent_and_known_ones_coloured() {
        let cache = cache_with(&[(ChunkPos::new(0, 0), flat(2))]);
        // 1 pixel per block, block (0,0) at the top left pixel.
        let view = Viewport::new(16.0, 16.0, 1.0, 32, 32);
        let mut buf = vec![9u8; 32 * 32 * 4];
        assert!(render(&view, &cache, &pal, &mut buf));
        let px = |x: usize, y: usize| <[u8; 4]>::try_from(&buf[(y * 32 + x) * 4..][..4]).unwrap();
        assert_eq!(px(0, 5)[0], 20);
        assert_eq!(px(15, 15)[0], 20);
        assert_eq!(px(16, 5), UNEXPLORED);
        assert_eq!(px(5, 16), UNEXPLORED);
    }

    #[test]
    fn a_wrong_sized_buffer_is_refused_untouched() {
        let cache = cache_with(&[]);
        let view = Viewport::new(0.0, 0.0, 1.0, 4, 4);
        let mut buf = vec![7u8; 10];
        assert!(!render(&view, &cache, &pal, &mut buf));
        assert!(buf.iter().all(|&b| b == 7));
    }

    #[test]
    fn height_against_the_north_neighbour_sets_the_shade() {
        let mut t = flat(1);
        // column (3, 5) is higher than (3, 4); column (3, 8) is lower than (3, 7)
        t.height[ChunkTile::index(3, 5)] = 70;
        t.height[ChunkTile::index(3, 8)] = 50;
        let cache = cache_with(&[(ChunkPos::new(0, 0), t)]);
        let view = Viewport::new(8.0, 8.0, 1.0, 16, 16);
        let mut buf = vec![0u8; 16 * 16 * 4];
        render(&view, &cache, &pal, &mut buf);
        let shade = |x: usize, y: usize| buf[(y * 16 + x) * 4 + 1];
        assert_eq!(shade(3, 5), 2, "higher than north is light");
        assert_eq!(shade(3, 8), 0, "lower than north is dark");
        assert_eq!(shade(3, 3), 1, "level is normal");
    }

    #[test]
    fn deeper_water_is_drawn_darker() {
        let mut t = flat(3);
        t.depth[ChunkTile::index(0, 1)] = 2;
        t.depth[ChunkTile::index(1, 1)] = 6;
        t.depth[ChunkTile::index(2, 1)] = 20;
        let cache = cache_with(&[(ChunkPos::new(0, 0), t)]);
        let view = Viewport::new(8.0, 8.0, 1.0, 16, 16);
        let mut buf = vec![0u8; 16 * 16 * 4];
        render(&view, &cache, &pal, &mut buf);
        let shade = |x: usize, y: usize| buf[(y * 16 + x) * 4 + 1];
        assert_eq!((shade(0, 1), shade(1, 1), shade(2, 1)), (2, 1, 0));
    }

    #[test]
    fn negative_coordinates_sample_the_right_chunk() {
        let cache = cache_with(&[(ChunkPos::new(-1, -1), flat(4))]);
        let view = Viewport::new(0.0, 0.0, 1.0, 32, 32);
        let mut buf = vec![0u8; 32 * 32 * 4];
        render(&view, &cache, &pal, &mut buf);
        assert_eq!(
            buf[(8 * 32 + 8) * 4],
            40,
            "block (-8,-8) is in chunk (-1,-1)"
        );
        assert_eq!(buf[(24 * 32 + 24) * 4 + 3], 0, "block (8,8) is unexplored");
    }

    #[test]
    fn request_visible_loads_a_few_regions_per_call() {
        use crate::store::{RegionStorage, region_key};
        let mut seed = cache_with(&[]);
        for x in -1..=0 {
            for z in -1..=0 {
                seed.put_tile(ChunkPos::new(x * 32, z * 32), flat(1));
            }
        }
        seed.flush().unwrap();
        let storage = {
            let mut s = MemStorage::default();
            for x in -1..=0 {
                for z in -1..=0 {
                    let key = region_key("d", Layer::Surface, crate::coords::RegionPos::new(x, z));
                    s.save(&key, seed.storage().files.get(&key).unwrap())
                        .unwrap();
                }
            }
            s
        };
        let mut cache = RegionCache::new(storage, "d", Layer::Surface, 1 << 30);
        let view = Viewport::new(0.0, 0.0, 1.0, 1000, 1000);
        assert_eq!(request_visible(&view, &mut cache, 16, 2), 2);
        assert_eq!(request_visible(&view, &mut cache, 16, 2), 2);
        assert!(cache.stats().loads >= 4);
        assert_eq!(
            request_visible(&view, &mut cache, 16, 100),
            view.visible_regions(16).len() - 4
        );
    }
}
