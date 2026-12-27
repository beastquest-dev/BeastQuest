//! AQW build: the allocator's free pages go back to the system by themselves. A forced
//! collect once a minute, and shortly after a map change when no fight is going on. Measured
//! on macOS: the footprint fell by 100 MB in a quiet room and 220 MB in a crowded one, for a
//! pause of about 7 ms.
//!
//! Every thread only ever collects its own heap (and the shared arenas), which mimalloc
//! allows at any time. The game's thread does it here and now, the worker threads when they
//! are next free, so nothing waits for a busy worker.
//!
//! On by default on macOS and Linux. Not on Windows, where the same collect took 27-33 ms in
//! a real session. `RUFFLE_HEAP_COLLECT=off` or the `no-heap-cleanup` switch turns it off;
//! any other value of the variable turns it on everywhere.

use std::sync::Mutex;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(60);
/// How long after a map change: the new map is loaded and the old one let go by then.
const AFTER_MAP: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Schedule {
    last: Option<Instant>,
    map: String,
    changed: Option<Instant>,
}

impl Schedule {
    /// Whether to clean up now. `busy`: a fight or a map load is going on, which the clean-up
    /// after a map change waits out (the one every minute does not).
    fn due(&mut self, now: Instant, map: &str, busy: bool) -> bool {
        let last = *self.last.get_or_insert(now);
        if !map.is_empty() && map != self.map {
            if !self.map.is_empty() {
                self.changed = Some(now);
            }
            self.map = map.to_string();
        }
        let settled = self.changed.is_some_and(|at| now - at >= AFTER_MAP);
        if now - last < EVERY && !(settled && !busy) {
            return false;
        }
        self.last = Some(now);
        if settled {
            self.changed = None;
        }
        true
    }
}

fn enabled(variable: Option<&str>, switched_off: bool, windows: bool) -> bool {
    match variable {
        Some(value) => !(value.eq_ignore_ascii_case("off") || value == "0"),
        None => !switched_off && !windows,
    }
}

/// Called every few seconds from the game's thread.
pub fn tick(bot: Option<&grimlite_bot::Bot>) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        enabled(
            std::env::var("RUFFLE_HEAP_COLLECT").ok().as_deref(),
            crate::mugetsu::exe_flag("no-heap-cleanup"),
            cfg!(windows),
        )
    });
    if !on {
        return;
    }
    // (2 is the game's state for "in combat".)
    let (map, busy) = bot
        .map(|bot| bot.read_player(|p| (p.map.clone(), p.state == 2 || p.map_loading)))
        .unwrap_or_default();
    static SCHEDULE: Mutex<Option<Schedule>> = Mutex::new(None);
    let due = SCHEDULE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Schedule::default)
        .due(Instant::now(), &map, busy);
    if due {
        clean();
    }
}

fn clean() {
    let before = crate::mugetsu::task_manager_mb();
    let started = Instant::now();
    // SAFETY: a plain call into the allocator, from a thread that allocates with it.
    unsafe { libmimalloc_sys::mi_collect(true) };
    let took = started.elapsed().as_secs_f64() * 1000.0;
    // SAFETY: as above, on each worker thread.
    ruffle_render_wgpu::on_every_worker_later(|| unsafe { libmimalloc_sys::mi_collect(true) });
    // The figure after is read once the workers have had their turn.
    let spawned = std::thread::Builder::new()
        .name("heap clean-up".to_string())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            let after = crate::mugetsu::task_manager_mb();
            tracing::info!(
                target: "ruffle_aqw_perf",
                "heap clean-up: footprint {before} -> {after} MB, {took:.1} ms on the game's thread"
            );
        });
    if let Err(error) = spawned {
        tracing::warn!("heap clean-up: no thread to report it ({error})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn once_a_minute_and_after_a_map_change_out_of_a_fight() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut schedule = Schedule::default();
        assert!(!schedule.due(at(0), "battleon-1", false));
        assert!(!schedule.due(at(59), "battleon-1", false));
        assert!(schedule.due(at(60), "battleon-1", true), "the minute's, in a fight too");
        assert!(!schedule.due(at(65), "yulgar-1", false), "not yet settled");
        assert!(!schedule.due(at(76), "yulgar-1", true), "a fight");
        assert!(schedule.due(at(80), "yulgar-1", false));
        assert!(!schedule.due(at(95), "yulgar-1", false), "once for each change");
        assert!(!schedule.due(at(100), "", false), "logged out is no map change");
        assert!(schedule.due(at(140), "yulgar-1", false));
    }

    #[test]
    fn the_switches() {
        assert!(enabled(None, false, false));
        assert!(!enabled(None, true, false));
        assert!(!enabled(None, false, true));
        assert!(!enabled(Some("off"), false, false));
        assert!(!enabled(Some("0"), false, false));
        assert!(enabled(Some("all"), true, true));
    }
}
