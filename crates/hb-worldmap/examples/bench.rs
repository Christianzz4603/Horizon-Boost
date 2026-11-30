//! Codec and render timings on *synthetic* terrain.
//!
//! Run with `cargo run --release -p hb-worldmap --example bench`. The terrain
//! is a smooth sine landscape with a flat sea, not real world data, so the
//! sizes show the format's behaviour on smooth and flat ground, not what a
//! player's saved worlds will compress to. Timings are wall-clock on
//! whatever machine runs it.

use hb_worldmap::codec;
use hb_worldmap::render::{Shade, render};
use hb_worldmap::store::{MemStorage, RegionCache};
use hb_worldmap::{ChunkPos, ChunkTile, Layer, Region, RegionPos, Viewport};
use std::time::Instant;

fn rolling(chunk: ChunkPos) -> ChunkTile {
    let mut t = ChunkTile::default();
    let (bx, bz) = chunk.min_block();
    for z in 0..16 {
        for x in 0..16 {
            let (wx, wz) = (f64::from(bx + x), f64::from(bz + z));
            let h = 64.0 + 10.0 * (wx * 0.02).sin() + 8.0 * (wz * 0.03).cos();
            let h = h as i16;
            let i = ChunkTile::index(x as usize, z as usize);
            t.height[i] = h.max(62);
            t.depth[i] = if h < 62 { (62 - h) as u8 } else { 0 };
            t.color[i] = if h < 62 { 12 } else { 1 + (h as u8 / 6) % 8 };
        }
    }
    t
}

fn flat() -> ChunkTile {
    let mut t = ChunkTile::default();
    t.color.fill(12);
    t.height.fill(62);
    t.depth.fill(5);
    t
}

fn region_of(f: impl Fn(ChunkPos) -> ChunkTile, pos: RegionPos) -> Region {
    let mut r = Region::new(pos);
    for slot in 0..1024 {
        let c = pos.chunk_at(slot);
        r.set_tile(c, f(c));
    }
    r
}

fn time<T>(label: &str, reps: u32, mut f: impl FnMut() -> T) -> f64 {
    let start = Instant::now();
    for _ in 0..reps {
        std::hint::black_box(f());
    }
    let ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(reps);
    println!("  {label}: {ms:.3} ms");
    ms
}

fn main() {
    let raw = 1024 * std::mem::size_of::<ChunkTile>();
    println!("raw region: {} KiB (1024 full chunks)", raw / 1024);
    for (name, region) in [
        ("rolling land", region_of(rolling, RegionPos::new(0, 0))),
        ("flat sea", region_of(|_| flat(), RegionPos::new(1, 0))),
    ] {
        let bytes = codec::encode(&region);
        println!(
            "{name}: {} KiB encoded, {:.1}x smaller, {:.0} B per chunk",
            bytes.len() / 1024,
            raw as f64 / bytes.len() as f64,
            bytes.len() as f64 / region.chunk_count() as f64
        );
        time("encode", 50, || codec::encode(&region));
        time("decode", 50, || codec::decode(&bytes).unwrap());
    }

    let mut cache = RegionCache::new(MemStorage::default(), "d", Layer::Surface, 1 << 30);
    for rz in -2..2 {
        for rx in -2..2 {
            let r = region_of(rolling, RegionPos::new(rx, rz));
            for (slot, t) in r.iter() {
                cache.put_tile(r.pos().chunk_at(slot), t.clone());
            }
        }
    }
    let palette = |c: u8, s: Shade| {
        let k = match s {
            Shade::Dark => 180u16,
            Shade::Normal => 220,
            Shade::Light => 255,
        };
        let v = (u16::from(c) * 16 * k / 255) as u8;
        [v, v, v, 255]
    };
    println!("render 1920x1080 over 16 resident regions:");
    for scale in [1.0, 0.25, 1.0 / 16.0] {
        let view = Viewport::new(0.0, 0.0, scale, 1920, 1080);
        let mut buf = vec![0u8; 1920 * 1080 * 4];
        time(&format!("scale {scale:.4} px/block"), 10, || {
            render(&view, &cache, &palette, &mut buf)
        });
    }
}
