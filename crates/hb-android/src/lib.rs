//! Android device tuning for Horizon Boost.
//!
//! Pure, dependency-free data and policy. The integration layer (JNI/NDK) reads
//! `ro.hardware`, `ro.board.platform`, the GPU name and RAM, calls
//! [`classify`], and applies the returned [`DevicePreset`].
//!
//! IMPORTANT: preset numbers are conservative starting points, not measured
//! results. Validate on real devices with `hb-profiler` before trusting them.

use hb_governor::GovernorConfig;

/// Raw facts about the device, gathered by the platform layer.
#[derive(Debug, Clone, Default)]
pub struct DeviceInfo {
    pub hardware: String,
    pub platform: String,
    pub gpu_name: String,
    pub ram_mb: u32,
    pub refresh_hz: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuFamily {
    Adreno,
    Mali,
    PowerVr,
    Xclipse,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Low,
    Mid,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineCachePolicy {
    /// Persist the Vulkan pipeline cache to disk and reload it on start.
    PersistToDisk,
    /// Keep it in memory only (low-storage or low-RAM devices).
    MemoryOnly,
}

/// Settings to apply for a device class.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DevicePreset {
    pub gpu: GpuFamily,
    pub tier: Tier,
    pub governor: GovernorConfig,
    pub pipeline_cache: PipelineCachePolicy,
    /// Ask Android for sustained-performance mode (Window#setSustainedPerformanceMode).
    pub request_sustained_performance: bool,
    /// Ask Android's Game Mode / ADPF hint session to be active while playing.
    pub use_performance_hints: bool,
}

pub fn gpu_family(gpu_name: &str) -> GpuFamily {
    let n = gpu_name.to_ascii_lowercase();
    if n.contains("adreno") {
        GpuFamily::Adreno
    } else if n.contains("mali") {
        GpuFamily::Mali
    } else if n.contains("powervr") || n.contains("img") {
        GpuFamily::PowerVr
    } else if n.contains("xclipse") {
        GpuFamily::Xclipse
    } else {
        GpuFamily::Unknown
    }
}

/// Coarse tier from RAM and GPU generation hints. Deliberately simple; unknown
/// hardware falls to `Mid` so it is neither starved nor overdriven.
pub fn tier(info: &DeviceInfo) -> Tier {
    let gpu = info.gpu_name.to_ascii_lowercase();
    let high_gpu = ["adreno 7", "adreno (tm) 7", "mali-g7", "mali-g9", "xclipse"]
        .iter()
        .any(|p| gpu.contains(p));
    let low_gpu = [
        "adreno 5",
        "adreno (tm) 5",
        "mali-g5",
        "mali-t",
        "mali-g31",
        "powervr",
    ]
    .iter()
    .any(|p| gpu.contains(p));
    match (info.ram_mb, high_gpu, low_gpu) {
        (r, _, true) if r < 6_144 => Tier::Low,
        (r, true, _) if r >= 8_192 => Tier::High,
        (r, _, _) if r < 4_096 => Tier::Low,
        _ => Tier::Mid,
    }
}

pub fn classify(info: &DeviceInfo) -> DevicePreset {
    let tier = tier(info);
    let target = match (tier, info.refresh_hz) {
        (Tier::Low, _) => 30,
        (Tier::Mid, hz) if hz >= 90 => 45,
        (Tier::Mid, _) => 60,
        (Tier::High, hz) if hz >= 120 => 90,
        (Tier::High, _) => 60,
    };
    let (min_scale, step_down) = match tier {
        Tier::Low => (0.40, 0.10),
        Tier::Mid => (0.50, 0.10),
        Tier::High => (0.60, 0.05),
    };
    DevicePreset {
        gpu: gpu_family(&info.gpu_name),
        tier,
        governor: GovernorConfig {
            target_fps: target,
            min_scale,
            step_down,
            ..GovernorConfig::default()
        },
        pipeline_cache: if info.ram_mb < 3_072 {
            PipelineCachePolicy::MemoryOnly
        } else {
            PipelineCachePolicy::PersistToDisk
        },
        request_sustained_performance: tier != Tier::High,
        use_performance_hints: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(gpu: &str, ram: u32, hz: u32) -> DeviceInfo {
        DeviceInfo {
            gpu_name: gpu.into(),
            ram_mb: ram,
            refresh_hz: hz,
            ..Default::default()
        }
    }

    #[test]
    fn detects_gpu_families() {
        assert_eq!(gpu_family("Adreno (TM) 740"), GpuFamily::Adreno);
        assert_eq!(gpu_family("Mali-G57 MC2"), GpuFamily::Mali);
        assert_eq!(gpu_family("something"), GpuFamily::Unknown);
    }

    #[test]
    fn flagship_is_high_tier_with_high_refresh_target() {
        let p = classify(&dev("Adreno (TM) 740", 12_288, 120));
        assert_eq!(p.tier, Tier::High);
        assert_eq!(p.governor.target_fps, 90);
        assert!(!p.request_sustained_performance);
    }

    #[test]
    fn old_mali_small_ram_is_low_tier_30fps() {
        let p = classify(&dev("Mali-G52 MC2", 3_072, 60));
        assert_eq!(p.tier, Tier::Low);
        assert_eq!(p.governor.target_fps, 30);
        assert!(p.governor.min_scale < 0.5);
    }

    #[test]
    fn unknown_gpu_defaults_to_mid_without_starving() {
        let p = classify(&dev("", 6_144, 60));
        assert_eq!(p.tier, Tier::Mid);
        assert_eq!(p.governor.target_fps, 60);
    }

    #[test]
    fn tiny_ram_keeps_pipeline_cache_in_memory() {
        assert_eq!(
            classify(&dev("Mali-G52", 2_048, 60)).pipeline_cache,
            PipelineCachePolicy::MemoryOnly
        );
    }
}
