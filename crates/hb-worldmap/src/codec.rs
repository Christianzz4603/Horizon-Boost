//! The on-disk format of one region.
//!
//! ```text
//! "HBWM" | version u8 | region x i32 | region z i32 | chunk count u16
//! presence bitmap, 128 bytes (bit s of byte s/8 = slot s has a tile)
//! per present tile, in slot order:
//!     colour plane  : (run u8 1..=255, value u8) pairs until 256 columns
//!     height plane  : zigzag-varint deltas from the previous column; a zero
//!                     delta is followed by a count byte 1..=255 of zero deltas
//!                     in a row, until 256 columns
//!     depth plane   : (run u8 1..=255, value u8) pairs until 256 columns
//! checksum u32 (FNV-1a of every byte before it)
//! ```
//!
//! All integers are little-endian. Decoding never panics on bad input: a
//! damaged file is reported as an error so the caller can discard it and
//! rescan instead of crashing.

use crate::coords::{REGION_SLOTS, RegionPos};
use crate::region::Region;
use crate::tile::{COLUMNS, ChunkTile};

const MAGIC: &[u8; 4] = b"HBWM";
/// The only version written; readers reject others rather than guess.
pub const VERSION: u8 = 1;
const BITMAP_BYTES: usize = REGION_SLOTS / 8;

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    Truncated,
    BadMagic,
    UnsupportedVersion(u8),
    BadChecksum,
    Corrupt(&'static str),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Truncated => write!(f, "region data is truncated"),
            DecodeError::BadMagic => write!(f, "not a region file"),
            DecodeError::UnsupportedVersion(v) => write!(f, "unsupported region version {v}"),
            DecodeError::BadChecksum => write!(f, "region checksum mismatch"),
            DecodeError::Corrupt(why) => write!(f, "corrupt region: {why}"),
        }
    }
}

impl std::error::Error for DecodeError {}

fn fnv1a(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn put_rle(out: &mut Vec<u8>, plane: &[u8; COLUMNS]) {
    let mut i = 0;
    while i < COLUMNS {
        let v = plane[i];
        let mut run = 1;
        while i + run < COLUMNS && plane[i + run] == v && run < 255 {
            run += 1;
        }
        out.push(run as u8);
        out.push(v);
        i += run;
    }
}

fn put_zigzag(out: &mut Vec<u8>, value: i32) {
    let mut z = ((value << 1) ^ (value >> 31)) as u32;
    while z >= 0x80 {
        out.push((z & 0x7f) as u8 | 0x80);
        z >>= 7;
    }
    out.push(z as u8);
}

fn put_heights(out: &mut Vec<u8>, heights: &[i16; COLUMNS]) {
    let mut prev = 0i32;
    let mut i = 0;
    while i < COLUMNS {
        let delta = i32::from(heights[i]) - prev;
        if delta == 0 {
            let mut run = 1;
            while i + run < COLUMNS && heights[i + run] == heights[i] && run < 255 {
                run += 1;
            }
            put_zigzag(out, 0);
            out.push(run as u8);
            i += run;
        } else {
            put_zigzag(out, delta);
            prev = i32::from(heights[i]);
            i += 1;
        }
    }
}

/// Serializes a region.
pub fn encode(region: &Region) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + BITMAP_BYTES + region.chunk_count() * 200);
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&region.pos().x.to_le_bytes());
    out.extend_from_slice(&region.pos().z.to_le_bytes());
    out.extend_from_slice(&(region.chunk_count() as u16).to_le_bytes());
    let mut bitmap = [0u8; BITMAP_BYTES];
    for (slot, _) in region.iter() {
        bitmap[slot / 8] |= 1 << (slot % 8);
    }
    out.extend_from_slice(&bitmap);
    for (_, tile) in region.iter() {
        put_rle(&mut out, &tile.color);
        put_heights(&mut out, &tile.height);
        put_rle(&mut out, &tile.depth);
    }
    let sum = fnv1a(&out);
    out.extend_from_slice(&sum.to_le_bytes());
    out
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.at.checked_add(n).ok_or(DecodeError::Truncated)?;
        let s = self.data.get(self.at..end).ok_or(DecodeError::Truncated)?;
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }
    fn i32(&mut self) -> Result<i32, DecodeError> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn zigzag(&mut self) -> Result<i32, DecodeError> {
        let mut z: u32 = 0;
        for shift in (0..35).step_by(7) {
            let b = self.u8()?;
            z |= u32::from(b & 0x7f)
                .checked_shl(shift)
                .ok_or(DecodeError::Corrupt("varint overflow"))?;
            if b & 0x80 == 0 {
                return Ok(((z >> 1) as i32) ^ -((z & 1) as i32));
            }
        }
        Err(DecodeError::Corrupt("varint too long"))
    }
    fn heights(&mut self) -> Result<[i16; COLUMNS], DecodeError> {
        let mut plane = [0i16; COLUMNS];
        let mut prev = 0i32;
        let mut i = 0;
        while i < COLUMNS {
            let delta = self.zigzag()?;
            if delta == 0 {
                let run = self.u8()? as usize;
                if run == 0 || i + run > COLUMNS {
                    return Err(DecodeError::Corrupt("bad height run"));
                }
                plane[i..i + run].fill(prev as i16);
                i += run;
            } else {
                prev = prev
                    .checked_add(delta)
                    .ok_or(DecodeError::Corrupt("height overflow"))?;
                plane[i] =
                    i16::try_from(prev).map_err(|_| DecodeError::Corrupt("height out of range"))?;
                i += 1;
            }
        }
        Ok(plane)
    }
    fn rle(&mut self) -> Result<[u8; COLUMNS], DecodeError> {
        let mut plane = [0u8; COLUMNS];
        let mut i = 0;
        while i < COLUMNS {
            let run = self.u8()? as usize;
            let v = self.u8()?;
            if run == 0 || i + run > COLUMNS {
                return Err(DecodeError::Corrupt("bad run length"));
            }
            plane[i..i + run].fill(v);
            i += run;
        }
        Ok(plane)
    }
}

/// Parses a region. The position stored in the data is returned inside the
/// region; callers that expect a specific position should compare it.
pub fn decode(data: &[u8]) -> Result<Region, DecodeError> {
    if data.len() < MAGIC.len() {
        return Err(DecodeError::Truncated);
    }
    if &data[..4] != MAGIC {
        return Err(DecodeError::BadMagic);
    }
    if data.len() < 4 + 4 {
        return Err(DecodeError::Truncated);
    }
    let (body, sum) = data.split_at(data.len() - 4);
    if data[4] != VERSION {
        return Err(DecodeError::UnsupportedVersion(data[4]));
    }
    if fnv1a(body).to_le_bytes() != sum {
        return Err(DecodeError::BadChecksum);
    }
    let mut r = Reader { data: body, at: 5 };
    let pos = RegionPos::new(r.i32()?, r.i32()?);
    let count = r.u16()? as usize;
    let bitmap = r.take(BITMAP_BYTES)?;
    let present: usize = bitmap.iter().map(|b| b.count_ones() as usize).sum();
    if present != count {
        return Err(DecodeError::Corrupt("chunk count does not match bitmap"));
    }
    let mut region = Region::new(pos);
    for slot in 0..REGION_SLOTS {
        if bitmap[slot / 8] >> (slot % 8) & 1 == 0 {
            continue;
        }
        let color = r.rle()?;
        let height = r.heights()?;
        let depth = r.rle()?;
        region.load_slot(
            slot,
            ChunkTile {
                color,
                height,
                depth,
            },
        );
    }
    if r.at != body.len() {
        return Err(DecodeError::Corrupt("trailing bytes"));
    }
    Ok(region)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coords::ChunkPos;

    fn terrain(seed: u8) -> ChunkTile {
        let mut t = ChunkTile::default();
        for i in 0..COLUMNS {
            t.color[i] = 1 + (i as u8 / 40).wrapping_add(seed) % 12;
            t.height[i] = 60 + (i % 16) as i16 - (i / 16) as i16 / 2 + i16::from(seed);
            t.depth[i] = if i % 50 < 5 { 3 } else { 0 };
        }
        t
    }

    fn sample() -> Region {
        let mut r = Region::new(RegionPos::new(-2, 5));
        for (n, (x, z)) in [(-64, 160), (-33, 191), (-50, 170)].into_iter().enumerate() {
            r.set_tile(ChunkPos::new(x, z), terrain(n as u8));
        }
        r
    }

    #[test]
    fn a_region_round_trips() {
        let r = sample();
        let back = decode(&encode(&r)).expect("decodes");
        assert_eq!(back.pos(), r.pos());
        assert_eq!(back.chunk_count(), 3);
        assert!(!back.is_dirty());
        for (slot, t) in r.iter() {
            assert_eq!(back.tile(r.pos().chunk_at(slot)), Some(t));
        }
    }

    #[test]
    fn extreme_heights_round_trip() {
        let mut t = ChunkTile::default();
        t.color[0] = 1;
        for (i, h) in t.height.iter_mut().enumerate() {
            *h = if i % 2 == 0 { i16::MIN } else { i16::MAX };
        }
        let mut r = Region::new(RegionPos::new(0, 0));
        r.set_tile(ChunkPos::new(0, 0), t.clone());
        let back = decode(&encode(&r)).unwrap();
        assert_eq!(back.tile(ChunkPos::new(0, 0)), Some(&t));
    }

    #[test]
    fn an_empty_region_round_trips() {
        let r = Region::new(RegionPos::new(9, 9));
        let back = decode(&encode(&r)).unwrap();
        assert!(back.is_empty());
        assert_eq!(back.pos(), RegionPos::new(9, 9));
    }

    #[test]
    fn flat_terrain_compresses_well() {
        let mut t = ChunkTile::default();
        t.color.fill(3);
        t.height.fill(64);
        let mut r = Region::new(RegionPos::new(0, 0));
        for x in 0..32 {
            for z in 0..32 {
                r.set_tile(ChunkPos::new(x, z), t.clone());
            }
        }
        let bytes = encode(&r);
        let raw = 1024 * ChunkTile::heap_bytes();
        assert!(bytes.len() * 20 < raw, "{} vs {}", bytes.len(), raw);
    }

    #[test]
    fn damage_is_reported_not_panicked() {
        let good = encode(&sample());
        assert_eq!(decode(&[]), Err(DecodeError::Truncated));
        assert_eq!(decode(b"NOPE...."), Err(DecodeError::BadMagic));
        let mut v = good.clone();
        v[4] = 9;
        assert_eq!(decode(&v), Err(DecodeError::UnsupportedVersion(9)));
        let mut flipped = good.clone();
        let mid = flipped.len() / 2;
        flipped[mid] ^= 0x40;
        assert_eq!(decode(&flipped), Err(DecodeError::BadChecksum));
        for cut in [5, 20, good.len() / 2, good.len() - 1] {
            assert!(decode(&good[..cut]).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn a_valid_checksum_over_nonsense_is_still_rejected() {
        // Re-sign a payload whose run lengths overshoot the plane.
        let mut r = Region::new(RegionPos::new(0, 0));
        r.set_tile(ChunkPos::new(0, 0), terrain(1));
        let mut body = encode(&r);
        body.truncate(body.len() - 4);
        let first_run = 5 + 4 + 4 + 2 + BITMAP_BYTES;
        body[first_run] = 255;
        body[first_run + 2] = 255;
        let sum = fnv1a(&body);
        body.extend_from_slice(&sum.to_le_bytes());
        assert!(matches!(
            decode(&body),
            Err(DecodeError::Corrupt(_)) | Err(DecodeError::Truncated)
        ));
    }
}
