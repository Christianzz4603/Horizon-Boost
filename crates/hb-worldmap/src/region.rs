//! A region: up to 32x32 chunk tiles, loaded, saved and evicted as a unit.

use crate::coords::{ChunkPos, REGION_SLOTS, RegionPos};
use crate::tile::ChunkTile;

/// Sparse set of chunk tiles for one region.
#[derive(Debug, PartialEq, Eq)]
pub struct Region {
    pos: RegionPos,
    tiles: Vec<Option<Box<ChunkTile>>>,
    count: usize,
    dirty: bool,
}

impl Region {
    pub fn new(pos: RegionPos) -> Self {
        let mut tiles = Vec::with_capacity(REGION_SLOTS);
        tiles.resize_with(REGION_SLOTS, || None);
        Self {
            pos,
            tiles,
            count: 0,
            dirty: false,
        }
    }

    pub fn pos(&self) -> RegionPos {
        self.pos
    }

    /// Chunks with data.
    pub fn chunk_count(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// True when changed since it was loaded or last marked clean.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    /// The tile for a chunk of this region, if known. `None` also for a
    /// chunk that belongs to another region.
    pub fn tile(&self, chunk: ChunkPos) -> Option<&ChunkTile> {
        if chunk.region() != self.pos {
            return None;
        }
        self.tiles[chunk.slot()].as_deref()
    }

    /// Stores a tile. Returns true when the stored data changed (a new
    /// chunk, or different columns); an identical tile leaves the region
    /// clean so a rescan that found nothing new costs no disk write.
    /// A tile for a chunk of another region is ignored and returns false.
    pub fn set_tile(&mut self, chunk: ChunkPos, tile: ChunkTile) -> bool {
        if chunk.region() != self.pos {
            return false;
        }
        let slot = chunk.slot();
        if self.tiles[slot].as_deref() == Some(&tile) {
            return false;
        }
        if self.tiles[slot].is_none() {
            self.count += 1;
        }
        self.tiles[slot] = Some(Box::new(tile));
        self.dirty = true;
        true
    }

    /// Forgets a chunk. Returns true if it was known.
    pub fn remove_tile(&mut self, chunk: ChunkPos) -> bool {
        if chunk.region() != self.pos || self.tiles[chunk.slot()].take().is_none() {
            return false;
        }
        self.count -= 1;
        self.dirty = true;
        true
    }

    /// Tiles with their slots, in slot order.
    pub fn iter(&self) -> impl Iterator<Item = (usize, &ChunkTile)> {
        self.tiles
            .iter()
            .enumerate()
            .filter_map(|(slot, t)| t.as_deref().map(|t| (slot, t)))
    }

    /// Slot-indexed insert used by the codec; leaves the region clean.
    pub(crate) fn load_slot(&mut self, slot: usize, tile: ChunkTile) {
        if self.tiles[slot].is_none() {
            self.count += 1;
        }
        self.tiles[slot] = Some(Box::new(tile));
    }

    /// Approximate memory held, for cache budgeting.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + REGION_SLOTS * std::mem::size_of::<Option<Box<ChunkTile>>>()
            + self.count * ChunkTile::heap_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(c: u8) -> ChunkTile {
        let mut t = ChunkTile::default();
        t.color[0] = c;
        t
    }

    #[test]
    fn identical_tiles_do_not_dirty_the_region() {
        let mut r = Region::new(RegionPos::new(0, 0));
        let c = ChunkPos::new(2, 3);
        assert!(r.set_tile(c, tile(5)));
        assert!(r.is_dirty());
        r.mark_clean();
        assert!(!r.set_tile(c, tile(5)));
        assert!(!r.is_dirty());
        assert!(r.set_tile(c, tile(6)));
        assert!(r.is_dirty());
        assert_eq!(r.chunk_count(), 1);
    }

    #[test]
    fn chunks_of_other_regions_are_refused() {
        let mut r = Region::new(RegionPos::new(0, 0));
        assert!(!r.set_tile(ChunkPos::new(32, 0), tile(1)));
        assert!(r.is_empty());
        assert!(r.tile(ChunkPos::new(32, 0)).is_none());
    }

    #[test]
    fn removing_updates_the_count() {
        let mut r = Region::new(RegionPos::new(-1, -1));
        let c = ChunkPos::new(-1, -1);
        r.set_tile(c, tile(1));
        assert!(r.remove_tile(c));
        assert!(!r.remove_tile(c));
        assert!(r.is_empty());
    }
}
