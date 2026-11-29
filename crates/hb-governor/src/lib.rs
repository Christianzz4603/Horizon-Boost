//! Adaptive performance governor for Horizon Boost.
//!
//! A pure policy: it reads [`hb_profiler::FrameStats`] plus a [`ThermalState`]
//! and returns a [`Decision`] (render-resolution scale and optional FPS cap).
//! It does not touch a renderer. An integration layer applies the decision and
//! reports whether the change actually took effect.
//!
//! Goals, in order: keep frame pacing steady (p95 within the frame budget),
//! avoid oscillation (hysteresis + cooldown), and back off before the SoC
//! throttles itself.

use hb_profiler::FrameStats;

/// Device thermal pressure as reported by the platform layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum ThermalState {
    #[default]
    Nominal,
    Warm,
    Hot,
    Critical,
}

/// Why the governor produced its last decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    NotEnoughData,
    Steady,
    OverBudget,
    Headroom,
    ThermalLimit,
    Cooldown,
}

/// Tunables. Defaults target a 60 FPS goal on a phone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GovernorConfig {
    pub target_fps: u32,
    pub min_scale: f32,
    pub max_scale: f32,
    /// Scale removed on each downward step.
    pub step_down: f32,
    /// Scale added on each upward step (smaller than `step_down` on purpose).
    pub step_up: f32,
    /// Minimum frame samples before any decision is made.
    pub min_samples: usize,
    /// Ticks to wait after any change before changing again.
    pub cooldown_ticks: u32,
    /// Consecutive headroom ticks required before scaling up.
    pub upscale_streak: u32,
    /// Drop when p95 exceeds budget * this.
    pub over_budget_ratio: f64,
    /// Raise only when p95 is below budget * this (and p99 under the budget).
    pub headroom_ratio: f64,
}

impl Default for GovernorConfig {
    fn default() -> Self {
        Self {
            target_fps: 60,
            min_scale: 0.50,
            max_scale: 1.00,
            step_down: 0.10,
            step_up: 0.05,
            min_samples: 30,
            cooldown_ticks: 2,
            upscale_streak: 5,
            over_budget_ratio: 1.10,
            headroom_ratio: 0.80,
        }
    }
}

/// What the integration layer should apply.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decision {
    /// Render-resolution multiplier in `[min_scale, max_scale]`.
    pub resolution_scale: f32,
    /// Optional FPS limit; `None` means uncapped (up to the display).
    pub fps_cap: Option<u32>,
    pub reason: Reason,
}

#[derive(Debug, Clone)]
pub struct Governor {
    config: GovernorConfig,
    scale: f32,
    cooldown: u32,
    headroom_ticks: u32,
}

impl Governor {
    pub fn new(config: GovernorConfig) -> Self {
        let config = GovernorConfig {
            target_fps: config.target_fps.max(1),
            min_scale: config.min_scale.clamp(0.1, 1.0),
            max_scale: config
                .max_scale
                .clamp(config.min_scale.clamp(0.1, 1.0), 1.0),
            ..config
        };
        Self {
            scale: config.max_scale,
            config,
            cooldown: 0,
            headroom_ticks: 0,
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Highest scale allowed at a thermal level.
    fn thermal_ceiling(&self, thermal: ThermalState) -> f32 {
        let c = &self.config;
        let ceiling = match thermal {
            ThermalState::Nominal => c.max_scale,
            ThermalState::Warm => c.max_scale * 0.90,
            ThermalState::Hot => c.max_scale * 0.75,
            ThermalState::Critical => c.min_scale,
        };
        ceiling.clamp(c.min_scale, c.max_scale)
    }

    fn thermal_fps_cap(&self, thermal: ThermalState) -> Option<u32> {
        match thermal {
            ThermalState::Nominal | ThermalState::Warm => None,
            ThermalState::Hot => Some(self.config.target_fps),
            ThermalState::Critical => Some((self.config.target_fps / 2).max(1)),
        }
    }

    /// Feed the latest stats (call about once per second, not per frame).
    /// Pass `None` right after a scene/resolution change to skip the tick.
    pub fn update(&mut self, stats: Option<&FrameStats>, thermal: ThermalState) -> Decision {
        let c = self.config;
        let fps_cap = self.thermal_fps_cap(thermal);
        let ceiling = self.thermal_ceiling(thermal);

        // Thermal ceiling applies immediately, ignoring cooldown.
        if self.scale > ceiling + f32::EPSILON {
            self.scale = ceiling;
            self.cooldown = c.cooldown_ticks;
            self.headroom_ticks = 0;
            return self.decision(fps_cap, Reason::ThermalLimit);
        }

        let Some(stats) = stats.filter(|s| s.samples >= c.min_samples) else {
            return self.decision(fps_cap, Reason::NotEnoughData);
        };

        if self.cooldown > 0 {
            self.cooldown -= 1;
            return self.decision(fps_cap, Reason::Cooldown);
        }

        let budget_ms = 1_000.0 / f64::from(fps_cap.unwrap_or(c.target_fps).min(c.target_fps));

        if stats.p95_frame_time_ms > budget_ms * c.over_budget_ratio {
            self.headroom_ticks = 0;
            if self.scale > c.min_scale {
                self.scale = (self.scale - c.step_down).max(c.min_scale);
                self.cooldown = c.cooldown_ticks;
                return self.decision(fps_cap, Reason::OverBudget);
            }
            return self.decision(fps_cap, Reason::Steady);
        }

        let has_headroom = stats.p95_frame_time_ms < budget_ms * c.headroom_ratio
            && stats.p99_frame_time_ms < budget_ms;
        if has_headroom && self.scale < ceiling {
            self.headroom_ticks += 1;
            if self.headroom_ticks >= c.upscale_streak {
                self.headroom_ticks = 0;
                self.scale = (self.scale + c.step_up).min(ceiling);
                self.cooldown = c.cooldown_ticks;
                return self.decision(fps_cap, Reason::Headroom);
            }
        } else {
            self.headroom_ticks = 0;
        }
        self.decision(fps_cap, Reason::Steady)
    }

    fn decision(&self, fps_cap: Option<u32>, reason: Reason) -> Decision {
        Decision {
            resolution_scale: self.scale,
            fps_cap,
            reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hb_profiler::FrameWindow;
    use std::time::Duration;

    fn stats_at(ms: f64, n: usize) -> FrameStats {
        let mut w = FrameWindow::new(n);
        for _ in 0..n {
            w.record(Duration::from_secs_f64(ms / 1_000.0));
        }
        w.stats().unwrap()
    }

    fn gov() -> Governor {
        Governor::new(GovernorConfig::default())
    }

    #[test]
    fn needs_enough_samples() {
        let mut g = gov();
        let d = g.update(Some(&stats_at(40.0, 5)), ThermalState::Nominal);
        assert_eq!(d.reason, Reason::NotEnoughData);
        assert_eq!(d.resolution_scale, 1.0);
    }

    #[test]
    fn steps_down_when_over_budget_then_holds_in_cooldown() {
        let mut g = gov();
        let slow = stats_at(25.0, 60);
        let d = g.update(Some(&slow), ThermalState::Nominal);
        assert_eq!(d.reason, Reason::OverBudget);
        assert!((d.resolution_scale - 0.9).abs() < 1e-6);
        assert_eq!(
            g.update(Some(&slow), ThermalState::Nominal).reason,
            Reason::Cooldown
        );
    }

    #[test]
    fn never_drops_below_min_scale() {
        let mut g = gov();
        let slow = stats_at(50.0, 60);
        for _ in 0..100 {
            g.update(Some(&slow), ThermalState::Nominal);
        }
        assert!((g.scale() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn scales_up_only_after_sustained_headroom() {
        let mut g = gov();
        g.update(Some(&stats_at(25.0, 60)), ThermalState::Nominal); // down to 0.9
        let fast = stats_at(8.0, 60);
        let mut raised = false;
        for _ in 0..20 {
            if g.update(Some(&fast), ThermalState::Nominal).reason == Reason::Headroom {
                raised = true;
                break;
            }
        }
        assert!(raised);
        assert!(g.scale() > 0.9);
    }

    #[test]
    fn one_slow_tick_does_not_flip_flop() {
        let mut g = gov();
        g.update(Some(&stats_at(25.0, 60)), ThermalState::Nominal);
        let before = g.scale();
        for _ in 0..3 {
            g.update(Some(&stats_at(8.0, 60)), ThermalState::Nominal);
        }
        assert_eq!(g.scale(), before);
    }

    #[test]
    fn thermal_ceiling_applies_immediately() {
        let mut g = gov();
        let d = g.update(Some(&stats_at(8.0, 60)), ThermalState::Hot);
        assert_eq!(d.reason, Reason::ThermalLimit);
        assert!((d.resolution_scale - 0.75).abs() < 1e-6);
        assert_eq!(d.fps_cap, Some(60));
    }

    #[test]
    fn critical_halves_fps_and_hits_min_scale() {
        let mut g = gov();
        let d = g.update(None, ThermalState::Critical);
        assert_eq!(d.resolution_scale, 0.5);
        assert_eq!(d.fps_cap, Some(30));
    }

    #[test]
    fn recovers_after_thermal_clears() {
        let mut g = gov();
        g.update(None, ThermalState::Hot);
        let fast = stats_at(8.0, 60);
        for _ in 0..40 {
            g.update(Some(&fast), ThermalState::Nominal);
        }
        assert!((g.scale() - 1.0).abs() < 1e-6);
    }
}
