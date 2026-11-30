//! One chunk's worth of map data.
//!
//! The three planes mirror what a renderer needs to colour a column: a map
//! colour id (0 = nothing known), the surface height, and the depth of fluid
//! above the surface for water shading. Starling's `minimap.rs` produces the
//! same three values per column, so a host can feed this crate from it
//! without conversion.

use crate::coords::CHUNK_SIZE;

/// Columns in a chunk.
pub const COLUMNS: usize = (CHUNK_SIZE * CHUNK_SIZE) as usize;

/// What the map shows of each column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Layer {
    /// The top block.
    Surface,
    /// Underground: the floor below this height.
    Below(i32),
}

impl Layer {
    /// A short key fragment made of `[a-z0-9-]`.
    pub fn key(self) -> String {
        match self {
            Layer::Surface => "s".to_string(),
            Layer::Below(y) => format!("b{y}"),
        }
    }
}

/// Map data for the 16x16 columns of one chunk. Column `(x, z)` is at index
/// `z * 16 + x`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChunkTile {
    pub color: [u8; COLUMNS],
    pub height: [i16; COLUMNS],
    pub depth: [u8; COLUMNS],
}

impl Default for ChunkTile {
    fn default() -> Self {
        Self {
            color: [0; COLUMNS],
            height: [0; COLUMNS],
            depth: [0; COLUMNS],
        }
    }
}

impl ChunkTile {
    /// Index of column `(x, z)`, both in `0..16`.
    #[inline]
    pub fn index(x: usize, z: usize) -> usize {
        debug_assert!(x < 16 && z < 16);
        z * 16 + x
    }

    /// True when no column has a colour, so the tile carries no information.
    pub fn is_blank(&self) -> bool {
        self.color.iter().all(|&c| c == 0)
    }

    /// Bytes this tile occupies in memory, for budgeting.
    pub const fn heap_bytes() -> usize {
        std::mem::size_of::<ChunkTile>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_default_tile_is_blank() {
        assert!(ChunkTile::default().is_blank());
        let mut t = ChunkTile::default();
        t.color[ChunkTile::index(3, 4)] = 7;
        assert!(!t.is_blank());
    }

    #[test]
    fn layer_keys_use_only_key_characters() {
        for layer in [Layer::Surface, Layer::Below(64), Layer::Below(-8)] {
            let k = layer.key();
            assert!(
                k.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            );
        }
        assert_eq!(Layer::Below(-8).key(), "b-8");
    }
}
