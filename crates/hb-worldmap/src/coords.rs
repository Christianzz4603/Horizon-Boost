//! Block, chunk and region coordinates.
//!
//! A chunk is 16x16 columns; a region is 32x32 chunks (512x512 blocks), the
//! same grid the game stores its worlds in. All conversions use Euclidean
//! division so negative coordinates land in the right cell.

/// Columns along one side of a chunk.
pub const CHUNK_SIZE: i32 = 16;
/// Chunks along one side of a region.
pub const REGION_CHUNKS: i32 = 32;
/// Blocks along one side of a region.
pub const REGION_BLOCKS: i32 = CHUNK_SIZE * REGION_CHUNKS;
/// Chunk slots in a region.
pub const REGION_SLOTS: usize = (REGION_CHUNKS * REGION_CHUNKS) as usize;

/// A chunk's position in chunk units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

/// A region's position in region units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RegionPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    /// The chunk containing a block column.
    pub fn from_block(block_x: i32, block_z: i32) -> Self {
        Self {
            x: block_x.div_euclid(CHUNK_SIZE),
            z: block_z.div_euclid(CHUNK_SIZE),
        }
    }

    /// The region containing this chunk.
    pub fn region(self) -> RegionPos {
        RegionPos {
            x: self.x.div_euclid(REGION_CHUNKS),
            z: self.z.div_euclid(REGION_CHUNKS),
        }
    }

    /// Slot of this chunk inside its region, `0..REGION_SLOTS`.
    pub fn slot(self) -> usize {
        let lx = self.x.rem_euclid(REGION_CHUNKS);
        let lz = self.z.rem_euclid(REGION_CHUNKS);
        (lz * REGION_CHUNKS + lx) as usize
    }

    /// First block of this chunk, as `(x, z)`.
    pub fn min_block(self) -> (i32, i32) {
        (self.x * CHUNK_SIZE, self.z * CHUNK_SIZE)
    }
}

impl RegionPos {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    /// The chunk at `slot` of this region. `slot` must be `< REGION_SLOTS`.
    pub fn chunk_at(self, slot: usize) -> ChunkPos {
        debug_assert!(slot < REGION_SLOTS);
        let slot = slot as i32;
        ChunkPos {
            x: self.x * REGION_CHUNKS + slot % REGION_CHUNKS,
            z: self.z * REGION_CHUNKS + slot / REGION_CHUNKS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_blocks_land_in_the_chunk_below_zero() {
        assert_eq!(ChunkPos::from_block(0, 0), ChunkPos::new(0, 0));
        assert_eq!(ChunkPos::from_block(15, 15), ChunkPos::new(0, 0));
        assert_eq!(ChunkPos::from_block(16, -1), ChunkPos::new(1, -1));
        assert_eq!(ChunkPos::from_block(-16, -17), ChunkPos::new(-1, -2));
    }

    #[test]
    fn regions_split_at_32_chunks() {
        assert_eq!(ChunkPos::new(31, 31).region(), RegionPos::new(0, 0));
        assert_eq!(ChunkPos::new(32, -1).region(), RegionPos::new(1, -1));
        assert_eq!(ChunkPos::new(-32, -33).region(), RegionPos::new(-1, -2));
    }

    #[test]
    fn slot_and_chunk_at_are_inverse() {
        for region in [
            RegionPos::new(0, 0),
            RegionPos::new(-3, 7),
            RegionPos::new(5, -9),
        ] {
            for slot in 0..REGION_SLOTS {
                let chunk = region.chunk_at(slot);
                assert_eq!(chunk.region(), region);
                assert_eq!(chunk.slot(), slot);
            }
        }
    }
}
