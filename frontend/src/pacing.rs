//! Adaptive pacing for frame interpolation (`ruffle_core::frame_interpolation`).
//!
//! With interpolation enabled, the screen presents at the display's refresh interval (vsync),
//! while new in-between movie pictures are drawn every N-th refresh according to recent CPU and
//! render-thread costs. If the device cannot sustain at least 1.5 new pictures per SWF frame,
//! [`Pacing::plan`] falls back to drawing once per SWF frame.

use std::time::{Duration, Instant};

/// Render-thread time budget per second (milliseconds), budgeted independently of the engine
/// thread because picture command recording runs concurrently there.
const RENDER_THREAD_BUDGET_MS: f64 = 850.0;

/// Adaptive cadence controller for frame interpolation against a physical display refresh rate.
pub struct Pacing {
    draw_cost_ms: f64,
    frame_cost_ms: f64,
    thread_cost_ms: f64,
    pipeline_ms: f64,
    in_flight: u32,
    draw_divisor: u32,
    picture_due: Instant,
    divisor_up_since: Option<Instant>,
    divisor_down_since: Option<Instant>,
    refresh_interval: Duration,
    rate: f64,
}

impl Default for Pacing {
    fn default() -> Self {
        Self::new()
    }
}

impl Pacing {
    /// Creates a new [`Pacing`] initialized to a 60 Hz refresh baseline.
    pub fn new() -> Self {
        Self {
            draw_cost_ms: 2.0,
            frame_cost_ms: 3.0,
            thread_cost_ms: 0.0,
            pipeline_ms: 0.0,
            in_flight: 1,
            draw_divisor: 1,
            picture_due: Instant::now(),
            divisor_up_since: None,
            divisor_down_since: None,
            refresh_interval: Duration::from_secs_f64(1.0 / 60.0),
            rate: 0.0,
        }
    }

    /// Returns the active display refresh interval.
    pub fn refresh_interval(&self) -> Duration {
        self.refresh_interval
    }

    /// Returns the steady interval between new interpolated pictures (`refresh_interval * draw_divisor`).
    pub fn picture_interval(&self) -> Duration {
        self.refresh_interval * self.draw_divisor
    }

    /// Computes the largest exact integer divisor of `display_mhz` that stays at or below 60 Hz
    /// (e.g. 60->60, 90->45, 120->60, 144->48 Hz). Prevents 90/120 Hz thermal throttling and
    /// unstable FPS oscillation on mobile SoCs while keeping zero VSync judder.
    pub fn target_mobile_millihertz(display_mhz: u32) -> u32 {
        let clamped = display_mhz.clamp(24_000, 360_000);
        let div = clamped.div_ceil(60_000).max(1);
        (clamped / div).max(24_000)
    }

    /// Updates the display refresh rate in millihertz (clamped to `[24_000, 360_000]`).
    /// Returns `true` when the interval changed.
    pub fn set_refresh_rate(&mut self, millihertz: u32) -> bool {
        let interval = Duration::from_secs_f64(1000.0 / f64::from(millihertz.clamp(24_000, 360_000)));
        let changed = interval != self.refresh_interval;
        self.refresh_interval = interval;
        changed
    }

    /// Returns the target new-picture rate per second while interpolating.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// Records the CPU duration (ms) of a tick that advanced one or more SWF frames.
    /// Single spikes (such as initial room loads) are capped at 3x the rolling average.
    pub fn record_frame(&mut self, frame_ms: f64) {
        let cost = frame_ms.min(self.frame_cost_ms * 3.0);
        self.frame_cost_ms = self.frame_cost_ms * 0.9 + cost * 0.1;
    }

    /// Records engine-thread time (ms) spent preparing/handing off a movie picture.
    pub fn record_draw(&mut self, movie_ms: f64) {
        let cost = movie_ms.min(self.draw_cost_ms * 3.0);
        self.draw_cost_ms = self.draw_cost_ms * 0.9 + cost * 0.1;
    }

    /// Returns the smoothed engine-thread draw cost (ms).
    pub fn draw_cost_ms(&self) -> f64 {
        self.draw_cost_ms
    }

    /// Records worker render-thread recording duration (ms) for one movie picture.
    pub fn record_thread(&mut self, ms: f64) {
        let bounded = if self.thread_cost_ms > 0.0 {
            ms.min(self.thread_cost_ms * 3.0)
        } else {
            ms
        };
        self.thread_cost_ms = self.thread_cost_ms * 0.9 + bounded * 0.1;
    }

    /// Records end-to-end pipeline latency (ms) when bounding in-flight frames explicitly.
    pub fn record_pipeline(&mut self, ms: f64) {
        let bounded = if self.pipeline_ms > 0.0 {
            ms.min(self.pipeline_ms * 3.0)
        } else {
            ms
        };
        self.pipeline_ms = self.pipeline_ms * 0.9 + bounded * 0.1;
    }

    /// Sets how many pictures may be in flight concurrently before pipeline latency caps divisor.
    pub fn set_in_flight(&mut self, pictures: u32) {
        self.in_flight = pictures.max(1);
    }

    /// Reports whether a draw starting at `started` should render a new interpolated picture
    /// according to the current refresh divisor.
    pub fn new_picture_due(&mut self, started: Instant) -> bool {
        let interval = self.refresh_interval * self.draw_divisor;
        let due = self.picture_due + interval;
        if started + self.refresh_interval / 2 >= due {
            self.picture_due = if started < due + interval {
                due
            } else {
                started
            };
            true
        } else {
            false
        }
    }

    /// Evaluates whether the device can sustain at least 1.5 new pictures per SWF frame
    /// (`true` = run interpolated refreshes every `refresh_interval / draw_divisor`).
    pub fn plan(&mut self, now: Instant, frame_rate: f64) -> bool {
        let refresh_hz = 1.0 / self.refresh_interval.as_secs_f64();
        let spare_ms = (650.0 - self.frame_cost_ms * frame_rate).max(100.0);
        let thread_cost_ms = self.thread_cost_ms;

        let divisor_for = |cost_ms: f64, thread_margin: f64| {
            let player = refresh_hz * cost_ms.max(0.5) / spare_ms;
            let thread = if thread_cost_ms > 0.0 {
                refresh_hz * (thread_cost_ms * thread_margin).max(0.5) / RENDER_THREAD_BUDGET_MS
            } else {
                0.0
            };
            player.max(thread).ceil().clamp(1.0, 16.0) as u32
        };

        let refresh_ms = self.refresh_interval.as_secs_f64() * 1000.0;
        let pipeline_divisor = |margin: f64| {
            if self.in_flight > 1 {
                return 1;
            }
            ((self.pipeline_ms * margin / refresh_ms).ceil() as u32).clamp(1, 16)
        };

        let needed = divisor_for(self.draw_cost_ms, 1.0).max(pipeline_divisor(1.15));
        let lasted = |since: &mut Option<Instant>, wanted: bool, secs: f64| {
            if !wanted {
                *since = None;
                return false;
            }
            now.duration_since(*since.get_or_insert(now)).as_secs_f64() >= secs
        };
        let affordable = divisor_for(self.draw_cost_ms * 1.3, 1.3).max(pipeline_divisor(1.4));
        let once_per_frame =
            (self.refresh_interval * self.draw_divisor).as_secs_f64() * 1.5 > 1.0 / frame_rate;
        let big_step = once_per_frame || affordable * 2 <= self.draw_divisor;

        if lasted(&mut self.divisor_up_since, needed > self.draw_divisor, 0.5)
            || lasted(
                &mut self.divisor_down_since,
                affordable < self.draw_divisor,
                if big_step { 2.0 } else { 4.5 },
            )
        {
            self.draw_divisor = needed;
            self.divisor_up_since = None;
            self.divisor_down_since = None;
        }

        let interval = self.refresh_interval * self.draw_divisor;
        self.rate = refresh_hz / f64::from(self.draw_divisor);
        interval.as_secs_f64() * 1.5 <= 1.0 / frame_rate
    }
}

#[cfg(test)]
mod tests {
    use super::Pacing;
    use std::time::{Duration, Instant};

    #[test]
    fn interpolation_activates_when_headroom_suffices() {
        let mut pacing = Pacing::new();
        assert!(pacing.set_refresh_rate(120_000));
        let now = Instant::now();
        assert!(pacing.plan(now, 24.0));
        assert!(pacing.rate() >= 60.0);
    }

    #[test]
    fn interpolation_steps_down_when_render_thread_saturated() {
        let mut pacing = Pacing::new();
        pacing.set_refresh_rate(60_000);
        for _ in 0..40 {
            pacing.record_thread(45.0);
        }
        let start = Instant::now();
        assert!(pacing.plan(start, 24.0));
        let after = start + Duration::from_millis(600);
        assert!(!pacing.plan(after, 24.0));
    }

    #[test]
    fn mobile_target_millihertz_picks_clean_integer_divisor_at_or_below_60hz() {
        assert_eq!(Pacing::target_mobile_millihertz(60_000), 60_000);
        assert_eq!(Pacing::target_mobile_millihertz(90_000), 45_000);
        assert_eq!(Pacing::target_mobile_millihertz(120_000), 60_000);
        assert_eq!(Pacing::target_mobile_millihertz(144_000), 48_000);
        assert_eq!(Pacing::target_mobile_millihertz(165_000), 55_000);
    }
}
