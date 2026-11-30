//! Persistent explored-area world map core for Horizon and Starling.
//!
//! The crate holds what a map needs that does not depend on the game's
//! renderer or on a UI toolkit:
//!
//! * [`coords`]: block, chunk and region coordinates.
//! * [`tile`] and [`region`]: per-chunk map data and the 32x32-chunk region
//!   that is loaded, saved and evicted as one unit.
//! * [`codec`]: a versioned, checksummed region file format.
//! * [`store`]: storage back ends and a memory-budgeted region cache.
//! * [`viewport`] and [`render`]: pan/zoom and rasterization to RGBA.
//! * [`waypoint`]: named places with a small text format.
//!
//! It has no dependencies, no `unsafe`, and no platform calls beyond the
//! optional [`store::FsStorage`], so it builds for desktop, Android and
//! `wasm32` alike. How tiles get *in* (scanning loaded chunks) and how the
//! picture gets *out* (a screen, a HUD) is the host's job; see
//! `docs/worldmap.md`.
#![forbid(unsafe_code)]

pub mod codec;
pub mod coords;
pub mod region;
pub mod render;
pub mod store;
pub mod tile;
pub mod viewport;
pub mod waypoint;

pub use coords::{ChunkPos, RegionPos};
pub use region::Region;
pub use store::{FsStorage, MemStorage, RegionCache, RegionStorage};
pub use tile::{ChunkTile, Layer};
pub use viewport::Viewport;
pub use waypoint::{Waypoint, WaypointSet};
