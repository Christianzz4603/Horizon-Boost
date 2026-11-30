# World map core (`hb-worldmap`)

A persistent, explored-area world map for Horizon and Starling, as a host-independent Rust crate. This page
covers what it is, what it deliberately is not, how it was checked, and what is missing.

## Why a library and not a mod

Starling's mod API (`crates/horizon-mod-sdk/wit/horizon.wit`, API 0.1) offers five interfaces: `log`, `game`
(local player and clock), `chat`, `hud` (up to 16 text lines per corner), and `storage` (4 MiB per mod). Its own
roadmap (`docs/api/mods.md`, "Not there yet") lists *reading blocks and biomes in loaded chunks*, *screens and UI*
and *keybinds* as future work. A map mod needs all three, so one cannot be written against the supported API today.

The client already has a **minimap** (`crates/horizon-client/src/minimap.rs`): a 128x128 image built from loaded
chunks, with each column's vanilla map colour, height and water depth. It forgets everything outside the loaded
chunks and has no full-screen, pannable view. This crate adds the missing half: remembering explored terrain on
disk, and drawing any part of it.

## What it contains

| Module | Purpose |
|---|---|
| `coords` | Block, chunk (16x16) and region (32x32 chunks) coordinates, Euclidean so negatives are right |
| `tile`, `region` | `ChunkTile` (colour id, height, fluid depth per column) and the sparse `Region` |
| `codec` | Versioned, checksummed region file format; damaged input is an error, never a panic |
| `store` | `RegionStorage` trait; `MemStorage`, `FsStorage` (atomic write-then-rename); `RegionCache` with an LRU memory budget |
| `viewport`, `render` | North-up pan and zoom-about-cursor; per-pixel sampling to RGBA; throttled region loading |
| `waypoint` | Named places, validation, nearest lookup, line-based text format |

The tile planes are the same three values `minimap.rs` already computes per column, so a host can pass them
through unchanged. Colours are not baked in: the host supplies a `Palette` from the game's own colour table.

## Design choices

- **No dependencies, no `unsafe`** (`#![forbid(unsafe_code)]`). Nothing but `FsStorage` touches the platform, and
  hosts that cannot use files implement `RegionStorage` instead, for example over a mod's `storage` interface.
  Keys are `<dimension>.<layer>.<x>.<z>`, at most 64 characters of `[a-z0-9_.-]`, the sandbox's key rules.
- **A damaged region means "unexplored"**, counted in `CacheStats::corrupt`, rather than a crash. A region stored
  under the wrong key is rejected the same way.
- **Unsaved exploration is never evicted.** If a save fails the cache exceeds its budget until storage works again.
- **An unchanged rescan costs nothing.** `Region::set_tile` compares before writing, so a region is only dirty when
  the data changed.
- **Rendering reads only resident regions.** `request_visible` loads at most N per call, nearest the centre first,
  so disk reads spread over frames.

## Region format (version 1)

```text
"HBWM" | version u8 | region x i32 | region z i32 | chunk count u16
presence bitmap, 128 bytes
per present tile: colour plane (run-length) | height plane (zigzag deltas, zero runs) | depth plane (run-length)
checksum u32 (FNV-1a of everything before it)
```

Little-endian throughout. Readers reject other versions instead of guessing. The checksum catches accidental damage,
not tampering.

## Measured

`cargo run --release -p hb-worldmap --example bench`. The terrain is **synthetic** (sine hills over a flat sea), so
the sizes show how the format behaves on smooth and flat ground, not on real worlds. Run on a 2-vCPU Xeon @ 2.1 GHz
cloud container; timings were noisy between runs.

| Case | Result |
|---|---|
| 1024 full chunks, raw | 1024 KiB |
| Rolling land, encoded | 144 KiB (7.1x smaller), about 1 ms encode, 0.5-0.7 ms decode |
| Flat sea, encoded | 11 KiB (92x smaller) |
| Render 1920x1080, 1 px/block, 16 resident regions | about 24 ms per frame on one thread |
| Same at 1/16 px/block | about 34 ms |

An earlier version of the render loop did two region-map lookups per pixel and took 96 ms at 1 px/block; memoizing
the chunk lookup along a row made it about 4x faster. An earlier height plane spent a byte per column even on flat
ground (about 265 B per chunk for flat sea); zero-run encoding brought that to 11 B.

## Tests

39 unit tests: coordinate edge cases, round-trips including extreme heights, truncation at several offsets, bit
flips, a valid checksum over invalid run lengths, budget eviction with data surviving, failing storage, atomic file
writes and bad keys, zoom invariants, shading, negative-coordinate sampling, waypoint validation and damaged text.

Not verified: builds for `wasm32-unknown-unknown` and `aarch64-linux-android`. The build container could not
download those targets. The crate has no dependencies and no platform calls beyond `std::fs` in `FsStorage`, so it
should build, but that has not been checked.

## Not done

- **Nothing feeds it yet.** Scanning loaded chunks into `ChunkTile`s, and drawing the buffer, need engine support
  in the client (or the mod API growing the interfaces above). This crate is the part that does not depend on that.
- **No level-of-detail pyramid.** Zoomed far out, each pixel samples one column, so distant terrain aliases and a
  frame costs more than at close range. Pre-reduced region summaries would fix both.
- **Frames are redrawn whole.** A host should render only when the view or a tile changed and keep the image
  between frames; there is no dirty-rectangle support.
- **One dimension and layer per `RegionCache`.** Hosts keep one cache per (dimension, layer).
- **No cave layers, overlays or chunk highlighting** beyond the `Layer` key.
- **No Android measurements.** Memory budgets and timings on real devices are unknown.

## Provenance

Written from scratch for this repository. The feature list (persistent regions, zoom levels, waypoints, cave
layers) was informed by a survey of the *names* of packages and classes in a decompiled copy of a third-party
Java map mod, supplied by the project owner. No code, algorithms, constants, names or file formats were taken
from it, and none of that source is in this repository.
