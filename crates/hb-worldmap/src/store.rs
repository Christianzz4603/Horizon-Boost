//! Region storage and the memory-budgeted cache in front of it.
//!
//! The host decides where bytes live by implementing [`RegionStorage`]:
//! files on desktop and Android ([`FsStorage`]), a mod's quota'd key/value
//! storage inside the sandbox, or memory in tests ([`MemStorage`]).

use crate::codec;
use crate::coords::{ChunkPos, RegionPos};
use crate::region::Region;
use crate::tile::{ChunkTile, Layer};
use std::collections::HashMap;
use std::path::PathBuf;

/// Longest key the mod `storage` interface accepts.
pub const MAX_KEY_LEN: usize = 64;

/// Byte storage addressed by short keys of `[a-z0-9_.-]`.
pub trait RegionStorage {
    fn load(&mut self, key: &str) -> Option<Vec<u8>>;
    fn save(&mut self, key: &str, data: &[u8]) -> Result<(), String>;
    fn remove(&mut self, key: &str);
}

/// Storage key of a region: `<dimension>.<layer>.<x>.<z>`, at most
/// [`MAX_KEY_LEN`] characters. A dimension name is lowercased with other
/// characters replaced by `_`; a name too long to fit is replaced by a hash
/// of itself.
pub fn region_key(dimension: &str, layer: Layer, pos: RegionPos) -> String {
    let mut dim: String = dimension
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '_' | '-') => c,
            ':' => '.',
            _ => '_',
        })
        .collect();
    let tail = format!(".{}.{}.{}", layer.key(), pos.x, pos.z);
    if dim.is_empty() || dim.len() + tail.len() > MAX_KEY_LEN {
        let mut h: u32 = 0x811c_9dc5;
        for b in dimension.bytes() {
            h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
        dim = format!("d{h:08x}");
    }
    format!("{dim}{tail}")
}

/// In-memory storage.
#[derive(Default)]
pub struct MemStorage {
    pub files: HashMap<String, Vec<u8>>,
}

impl RegionStorage for MemStorage {
    fn load(&mut self, key: &str) -> Option<Vec<u8>> {
        self.files.get(key).cloned()
    }
    fn save(&mut self, key: &str, data: &[u8]) -> Result<(), String> {
        self.files.insert(key.to_string(), data.to_vec());
        Ok(())
    }
    fn remove(&mut self, key: &str) {
        self.files.remove(key);
    }
}

/// One file per key in a folder. Writes go to a temporary file that is
/// renamed over the target, so a crash or a full disk leaves the previous
/// version intact instead of a half-written region.
pub struct FsStorage {
    dir: PathBuf,
}

impl FsStorage {
    pub fn new(dir: impl Into<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    fn path(&self, key: &str) -> Option<PathBuf> {
        let ok = !key.is_empty()
            && key.len() <= MAX_KEY_LEN
            && key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
            && !key.starts_with('.');
        ok.then(|| self.dir.join(format!("{key}.hbwm")))
    }
}

impl RegionStorage for FsStorage {
    fn load(&mut self, key: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(key)?).ok()
    }
    fn save(&mut self, key: &str, data: &[u8]) -> Result<(), String> {
        let path = self.path(key).ok_or("malformed key")?;
        let tmp = path.with_extension("hbwm.tmp");
        std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    }
    fn remove(&mut self, key: &str) {
        if let Some(path) = self.path(key) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Counters for the host's diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub loads: u64,
    pub saves: u64,
    pub evictions: u64,
    /// Stored regions that failed to decode and were treated as unexplored.
    pub corrupt: u64,
    pub save_failures: u64,
}

struct Entry {
    region: Region,
    last_used: u64,
}

/// Regions of one dimension and layer, kept within a memory budget.
///
/// The least recently used region is written (if changed) and dropped when
/// the budget is exceeded. The most recently used region is never evicted,
/// so the budget is a target, not a hard cap, for a single oversized region.
pub struct RegionCache<S: RegionStorage> {
    storage: S,
    dimension: String,
    layer: Layer,
    budget: usize,
    regions: HashMap<RegionPos, Entry>,
    clock: u64,
    stats: CacheStats,
}

impl<S: RegionStorage> RegionCache<S> {
    pub fn new(storage: S, dimension: &str, layer: Layer, budget_bytes: usize) -> Self {
        Self {
            storage,
            dimension: dimension.to_string(),
            layer,
            budget: budget_bytes,
            regions: HashMap::new(),
            clock: 0,
            stats: CacheStats::default(),
        }
    }

    pub fn stats(&self) -> CacheStats {
        self.stats
    }

    pub fn resident_regions(&self) -> usize {
        self.regions.len()
    }

    /// Approximate bytes held by resident regions.
    pub fn resident_bytes(&self) -> usize {
        self.regions.values().map(|e| e.region.approx_bytes()).sum()
    }

    pub fn storage(&self) -> &S {
        &self.storage
    }

    pub fn is_resident(&self, pos: RegionPos) -> bool {
        self.regions.contains_key(&pos)
    }

    fn key(&self, pos: RegionPos) -> String {
        region_key(&self.dimension, self.layer, pos)
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Makes a region resident, reading it from storage or starting it
    /// empty, and marks it most recently used. Returns false when the
    /// region came from neither (new and empty).
    pub fn ensure(&mut self, pos: RegionPos) -> bool {
        let now = self.tick();
        if let Some(e) = self.regions.get_mut(&pos) {
            e.last_used = now;
            return true;
        }
        let key = self.key(pos);
        let mut found = false;
        let region = match self.storage.load(&key) {
            Some(bytes) => match codec::decode(&bytes) {
                Ok(r) if r.pos() == pos => {
                    self.stats.loads += 1;
                    found = true;
                    r
                }
                _ => {
                    self.stats.corrupt += 1;
                    Region::new(pos)
                }
            },
            None => Region::new(pos),
        };
        self.regions.insert(
            pos,
            Entry {
                region,
                last_used: now,
            },
        );
        self.evict();
        found
    }

    /// Records a chunk's map data. Returns true when it changed what is
    /// stored.
    pub fn put_tile(&mut self, chunk: ChunkPos, tile: ChunkTile) -> bool {
        let pos = chunk.region();
        self.ensure(pos);
        self.regions
            .get_mut(&pos)
            .map(|e| e.region.set_tile(chunk, tile))
            .unwrap_or(false)
    }

    /// A chunk's tile if its region is resident. Never loads and never
    /// changes eviction order, so it is safe to call per pixel.
    pub fn tile(&self, chunk: ChunkPos) -> Option<&ChunkTile> {
        self.regions.get(&chunk.region())?.region.tile(chunk)
    }

    /// Writes every changed region.
    pub fn flush(&mut self) -> Result<(), String> {
        let mut first_err = None;
        let dirty: Vec<RegionPos> = self
            .regions
            .iter()
            .filter(|(_, e)| e.region.is_dirty())
            .map(|(p, _)| *p)
            .collect();
        for pos in dirty {
            if let Err(e) = self.write_region(pos) {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    fn write_region(&mut self, pos: RegionPos) -> Result<(), String> {
        let key = self.key(pos);
        let Some(entry) = self.regions.get_mut(&pos) else {
            return Ok(());
        };
        let result = if entry.region.is_empty() {
            self.storage.remove(&key);
            Ok(())
        } else {
            self.storage.save(&key, &codec::encode(&entry.region))
        };
        match result {
            Ok(()) => {
                entry.region.mark_clean();
                self.stats.saves += 1;
                Ok(())
            }
            Err(e) => {
                self.stats.save_failures += 1;
                Err(e)
            }
        }
    }

    fn evict(&mut self) {
        while self.regions.len() > 1 && self.resident_bytes() > self.budget {
            let Some(victim) = self
                .regions
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(p, _)| *p)
            else {
                return;
            };
            if self.regions[&victim].region.is_dirty() && self.write_region(victim).is_err() {
                // Keep unsaved exploration rather than lose it; the budget
                // is exceeded until storage works again.
                return;
            }
            self.regions.remove(&victim);
            self.stats.evictions += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(c: u8) -> ChunkTile {
        let mut t = ChunkTile::default();
        t.color.fill(c);
        t.height.fill(64);
        t
    }

    #[test]
    fn keys_fit_the_mod_storage_rules() {
        let ok = |k: &str| {
            !k.is_empty()
                && k.len() <= MAX_KEY_LEN
                && k.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
        };
        let k = region_key(
            "minecraft:the_nether",
            Layer::Below(-8),
            RegionPos::new(-12, 34),
        );
        assert_eq!(k, "minecraft.the_nether.b-8.-12.34");
        assert!(ok(&k));
        let long = "mod:".to_string() + &"x".repeat(100);
        let k2 = region_key(&long, Layer::Surface, RegionPos::new(i32::MIN, i32::MAX));
        assert!(ok(&k2), "{k2}");
        // Dimension ids are `namespace:path`; sanitising is lossless for those.
        assert_ne!(
            region_key("minecraft:overworld", Layer::Surface, RegionPos::new(0, 0)),
            region_key("minecraft:the_nether", Layer::Surface, RegionPos::new(0, 0)),
        );
    }

    #[test]
    fn an_explored_region_survives_a_restart() {
        let mut cache = RegionCache::new(
            MemStorage::default(),
            "minecraft:overworld",
            Layer::Surface,
            1 << 30,
        );
        assert!(cache.put_tile(ChunkPos::new(-1, 40), tile(9)));
        assert!(!cache.put_tile(ChunkPos::new(-1, 40), tile(9)));
        cache.flush().unwrap();
        let RegionCache { storage, .. } = cache;
        let mut again = RegionCache::new(storage, "minecraft:overworld", Layer::Surface, 1 << 30);
        assert!(again.ensure(RegionPos::new(-1, 1)));
        assert_eq!(again.tile(ChunkPos::new(-1, 40)), Some(&tile(9)));
        assert_eq!(again.stats().loads, 1);
    }

    #[test]
    fn the_budget_evicts_least_recently_used_and_keeps_data() {
        let one = Region::new(RegionPos::new(0, 0)).approx_bytes() + ChunkTile::heap_bytes();
        let mut cache = RegionCache::new(
            MemStorage::default(),
            "d",
            Layer::Surface,
            one * 2 + one / 2,
        );
        for i in 0..6 {
            cache.put_tile(ChunkPos::new(i * 32, 0), tile(i as u8 + 1));
        }
        assert!(
            cache.resident_regions() <= 3,
            "{}",
            cache.resident_regions()
        );
        assert!(cache.resident_bytes() <= one * 3);
        assert!(cache.stats().evictions >= 3);
        // the oldest regions were written before being dropped
        assert!(!cache.is_resident(RegionPos::new(0, 0)));
        assert!(cache.ensure(RegionPos::new(0, 0)));
        assert_eq!(cache.tile(ChunkPos::new(0, 0)), Some(&tile(1)));
    }

    #[test]
    fn a_damaged_region_is_treated_as_unexplored() {
        let mut storage = MemStorage::default();
        let key = region_key("d", Layer::Surface, RegionPos::new(0, 0));
        storage.save(&key, b"HBWM\x01garbage").unwrap();
        let mut cache = RegionCache::new(storage, "d", Layer::Surface, 1 << 30);
        assert!(!cache.ensure(RegionPos::new(0, 0)));
        assert_eq!(cache.stats().corrupt, 1);
        assert!(cache.put_tile(ChunkPos::new(0, 0), tile(2)));
    }

    #[test]
    fn a_region_stored_under_the_wrong_key_is_rejected() {
        let mut r = Region::new(RegionPos::new(5, 5));
        r.set_tile(ChunkPos::new(160, 160), tile(1));
        let mut storage = MemStorage::default();
        storage
            .save(
                &region_key("d", Layer::Surface, RegionPos::new(0, 0)),
                &codec::encode(&r),
            )
            .unwrap();
        let mut cache = RegionCache::new(storage, "d", Layer::Surface, 1 << 30);
        assert!(!cache.ensure(RegionPos::new(0, 0)));
        assert_eq!(cache.stats().corrupt, 1);
    }

    struct FailingStorage;
    impl RegionStorage for FailingStorage {
        fn load(&mut self, _: &str) -> Option<Vec<u8>> {
            None
        }
        fn save(&mut self, _: &str, _: &[u8]) -> Result<(), String> {
            Err("disk full".into())
        }
        fn remove(&mut self, _: &str) {}
    }

    #[test]
    fn unsaved_exploration_is_never_evicted_when_saving_fails() {
        let mut cache = RegionCache::new(FailingStorage, "d", Layer::Surface, 1);
        for i in 0..4 {
            cache.put_tile(ChunkPos::new(i * 32, 0), tile(1));
        }
        assert_eq!(cache.resident_regions(), 4);
        assert!(cache.flush().is_err());
        assert!(cache.stats().save_failures >= 1);
    }

    #[test]
    fn fs_storage_writes_atomically_and_rejects_bad_keys() {
        let dir = std::env::temp_dir().join(format!("hb-worldmap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut fs = FsStorage::new(&dir).unwrap();
        fs.save("a.s.0.0", b"one").unwrap();
        fs.save("a.s.0.0", b"two").unwrap();
        assert_eq!(fs.load("a.s.0.0").as_deref(), Some(&b"two"[..]));
        assert!(fs.save("../escape", b"x").is_err());
        assert!(fs.save("UPPER", b"x").is_err());
        assert!(fs.load("../escape").is_none());
        let leftovers = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "tmp")
            })
            .count();
        assert_eq!(leftovers, 0);
        fs.remove("a.s.0.0");
        assert!(fs.load("a.s.0.0").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
