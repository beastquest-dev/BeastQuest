//! How the app is drawing, for `perf.read` and `perf.measure`, and the performance settings a
//! control connection keeps at a value for a while (`perf.settings.hold`). The app feeds the
//! log from its window thread and reads the holds; nothing here touches the window or a file.

use super::protocol::{ControlError, ErrorCode};
use crate::options::HoldRefusal;
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

/// One-second samples kept.
pub const SAMPLES_KEPT: usize = 120;
/// The longest `perf.measure`, in seconds.
pub const MEASURE_MAX_SECS: i64 = 60;
/// Measurements that may go on at once.
const MEASURES_AT_ONCE: usize = 4;
/// Picture gaps one measurement keeps: a minute at 400 pictures a second.
const GAPS_KEPT: usize = 24_000;

/// What slows or hides the picture without being its cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pace {
    /// Minimized or covered: nothing is drawn.
    pub hidden: bool,
    /// The background pace is on (4 frames a second).
    pub background_pace: bool,
    /// The game's own Lag Killer is in force on the shown tab.
    pub lag_killer: bool,
}

/// About a second of drawing.
#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub secs: f64,
    pub game_frames: u64,
    /// Pictures of the game drawn.
    pub pictures: u32,
    /// Pictures sent to the screen (the app's own windows repaint too).
    pub presents: u32,
    pub render_ms_sum: f64,
    pub render_ms_max: f64,
    pub frame_ms_max: f64,
    pub slow_pictures: u32,
    pub slow_frames: u32,
    pub hitches: u32,
    /// Render counters by name, summed over the sample.
    pub counts: Vec<(&'static str, u32)>,
    pub memory_mb: u64,
    pub pace: Pace,
}

struct Measure {
    id: usize,
    start: Instant,
    last: Option<Instant>,
    gaps_ms: Vec<f32>,
    pictures: u32,
    render_ms_sum: f64,
    render_ms_max: f64,
    seen: Pace,
}

/// The app window's log.
pub static APP_LOG: LazyLock<Arc<PerfLog>> = LazyLock::new(Arc::default);

#[derive(Default)]
pub struct PerfLog {
    samples: Mutex<VecDeque<(Instant, Sample)>>,
    measures: Mutex<Vec<Measure>>,
    /// How many measurements go on: the window thread skips the lock while there is none.
    active: AtomicUsize,
    next: AtomicUsize,
    pace: Mutex<Pace>,
}

impl PerfLog {
    pub fn push(&self, now: Instant, sample: Sample) {
        let mut samples = self.samples.lock();
        while samples.len() >= SAMPLES_KEPT {
            samples.pop_front();
        }
        samples.push_back((now, sample));
    }

    /// The pace now; a measurement notes everything that came on while it went.
    pub fn set_pace(&self, pace: Pace) {
        *self.pace.lock() = pace;
        if self.active.load(Ordering::Acquire) == 0 {
            return;
        }
        for m in self.measures.lock().iter_mut() {
            m.see(pace);
        }
    }

    /// A picture of the game was drawn and took `render_ms`.
    pub fn picture(&self, now: Instant, render_ms: f64) {
        if self.active.load(Ordering::Acquire) == 0 {
            return;
        }
        for m in self.measures.lock().iter_mut() {
            if let Some(last) = m.last.replace(now)
                && m.gaps_ms.len() < GAPS_KEPT
            {
                m.gaps_ms.push(now.duration_since(last).as_secs_f32() * 1000.0);
            }
            m.pictures += 1;
            m.render_ms_sum += render_ms;
            m.render_ms_max = m.render_ms_max.max(render_ms);
        }
    }

    /// `perf.read`: the samples of the last `seconds`, summed up.
    pub fn read(&self, seconds: u64, now: Instant) -> Value {
        let span = Duration::from_secs(seconds);
        let samples = self.samples.lock();
        let used: Vec<&Sample> = samples
            .iter()
            .filter(|(at, _)| now.saturating_duration_since(*at) < span)
            .map(|(_, s)| s)
            .collect();
        let secs: f64 = used.iter().map(|s| s.secs).sum();
        let pictures: u32 = used.iter().map(|s| s.pictures).sum();
        let per_second = |n: f64| if secs > 0.0 { json!(round(n / secs)) } else { Value::Null };
        let per_picture = |n: f64| if pictures > 0 { json!(round(n / f64::from(pictures))) } else { Value::Null };
        let most = |f: fn(&Sample) -> f64| round(used.iter().map(|s| f(s)).fold(0.0, f64::max));
        let total = |f: fn(&Sample) -> u32| used.iter().map(|s| f(s)).sum::<u32>();
        let mut counts: Vec<(&'static str, u64)> = Vec::new();
        for (name, n) in used.iter().flat_map(|s| &s.counts) {
            match counts.iter_mut().find(|(have, _)| have == name) {
                Some((_, sum)) => *sum += u64::from(*n),
                None => counts.push((name, u64::from(*n))),
            }
        }
        let counts: Map<String, Value> =
            counts.into_iter().map(|(name, n)| (name.to_owned(), per_picture(n as f64))).collect();
        json!({
            "samples": used.len(),
            "seconds": round(secs),
            "game_fps": per_second(used.iter().map(|s| s.game_frames).sum::<u64>() as f64),
            "drawn_fps": per_second(f64::from(pictures)),
            "presented_fps": per_second(f64::from(total(|s| s.presents))),
            "render_ms": {
                "average": per_picture(used.iter().map(|s| s.render_ms_sum).sum()),
                "max": most(|s| s.render_ms_max),
            },
            "frame_ms_max": most(|s| s.frame_ms_max),
            "slow_renders": total(|s| s.slow_pictures),
            "slow_frames": total(|s| s.slow_frames),
            "hitches": total(|s| s.hitches),
            "per_picture": counts,
            "memory_mb": used.last().map(|s| s.memory_mb),
            "pace": pace_json(*self.pace.lock()),
            "pace_seen": pace_json(used.iter().fold(Pace::default(), |all, s| all.or(s.pace))),
        })
    }

    /// `perf.measure`: watches every picture for `length`, or until `run` is cleared.
    pub fn measure(&self, length: Duration, run: &AtomicBool) -> Result<Value, ControlError> {
        let start = Instant::now();
        let id = self.begin(start)?;
        while run.load(Ordering::Acquire) && start.elapsed() < length {
            std::thread::sleep(Duration::from_millis(20).min(length.saturating_sub(start.elapsed())));
        }
        let m = self.end(id);
        match m {
            Some(m) if run.load(Ordering::Acquire) => Ok(m.json(Instant::now())),
            _ => Err(ControlError::new(ErrorCode::Cancelled, "the measurement was stopped")),
        }
    }

    fn begin(&self, now: Instant) -> Result<usize, ControlError> {
        let mut measures = self.measures.lock();
        if measures.len() >= MEASURES_AT_ONCE {
            return Err(ControlError::new(ErrorCode::Busy, "too many measurements are going on"));
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        measures.push(Measure {
            id,
            start: now,
            last: None,
            gaps_ms: Vec::new(),
            pictures: 0,
            render_ms_sum: 0.0,
            render_ms_max: 0.0,
            seen: *self.pace.lock(),
        });
        self.active.store(measures.len(), Ordering::Release);
        Ok(id)
    }

    fn end(&self, id: usize) -> Option<Measure> {
        let mut measures = self.measures.lock();
        let at = measures.iter().position(|m| m.id == id)?;
        let m = measures.swap_remove(at);
        self.active.store(measures.len(), Ordering::Release);
        Some(m)
    }
}

impl Pace {
    pub fn or(self, other: Pace) -> Pace {
        Pace {
            hidden: self.hidden || other.hidden,
            background_pace: self.background_pace || other.background_pace,
            lag_killer: self.lag_killer || other.lag_killer,
        }
    }
}

fn pace_json(pace: Pace) -> Value {
    json!({
        "window_hidden": pace.hidden,
        "background_pace": pace.background_pace,
        "lag_killer": pace.lag_killer,
    })
}

impl Measure {
    fn see(&mut self, pace: Pace) {
        self.seen = self.seen.or(pace);
    }

    fn json(mut self, end: Instant) -> Value {
        let secs = end.duration_since(self.start).as_secs_f64();
        // A picture that never came is the worst gap of all.
        let since_last = end.duration_since(self.last.unwrap_or(self.start)).as_secs_f64() * 1000.0;
        self.gaps_ms.sort_by(f32::total_cmp);
        let gaps = &self.gaps_ms;
        let mean = |part: &[f32]| {
            (!part.is_empty()).then(|| round(part.iter().map(|g| f64::from(*g)).sum::<f64>() / part.len() as f64))
        };
        let slowest = &gaps[gaps.len() - gaps.len().div_ceil(100)..];
        let worst = gaps.last().map(|g| round(f64::from(*g).max(since_last)));
        json!({
            "seconds": round(secs),
            "pictures": self.pictures,
            "fps": round(f64::from(self.pictures) / secs.max(0.001)),
            "gap_ms": {
                "average": mean(gaps),
                "median": gaps.get(gaps.len() / 2).map(|g| round(f64::from(*g))),
                "worst_1_percent": mean(slowest),
                "worst": worst,
            },
            "render_ms": {
                "average": (self.pictures > 0).then(|| round(self.render_ms_sum / f64::from(self.pictures))),
                "max": (self.pictures > 0).then(|| round(self.render_ms_max)),
            },
            "pace_seen": pace_json(self.seen),
        })
    }
}

fn round(n: f64) -> f64 {
    (n * 100.0).round() / 100.0
}

/// A setting of Settings > Performance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerfField {
    RenderScale,
    FpsCap,
    SlowInBackground,
    MemoryLimitMb,
    WarnMb,
    LagPreset,
}

/// The values by name, in the order of the numbers they are held as.
const RENDER_SCALES: [&str; 4] = ["full", "balanced", "fast", "logical"];
const LAG_PRESETS: [&str; 3] = ["best", "balanced", "low"];

impl PerfField {
    pub const ALL: [PerfField; 6] = [
        PerfField::RenderScale,
        PerfField::FpsCap,
        PerfField::SlowInBackground,
        PerfField::MemoryLimitMb,
        PerfField::WarnMb,
        PerfField::LagPreset,
    ];

    pub fn name(self) -> &'static str {
        match self {
            PerfField::RenderScale => "render_scale",
            PerfField::FpsCap => "fps_cap",
            PerfField::SlowInBackground => "slow_in_background",
            PerfField::MemoryLimitMb => "memory_limit_mb",
            PerfField::WarnMb => "warn_mb",
            PerfField::LagPreset => "lag_preset",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == name)
    }

    /// The value as a request gives it, as the number it is held as.
    pub fn parse(self, value: &Value) -> Result<i64, ControlError> {
        let name = self.name();
        let choice = |all: &[&str]| {
            value
                .as_str()
                .and_then(|s| all.iter().position(|c| *c == s))
                .map(|i| i as i64)
                .ok_or_else(|| ControlError::bad_request(format!("`{name}` must be one of: {}", all.join(", "))))
        };
        let number = |ok: fn(i64) -> bool, rule: &str| {
            value
                .as_i64()
                .filter(|n| ok(*n))
                .ok_or_else(|| ControlError::bad_request(format!("`{name}` must be {rule}")))
        };
        match self {
            PerfField::RenderScale => choice(&RENDER_SCALES),
            PerfField::LagPreset => choice(&LAG_PRESETS),
            PerfField::SlowInBackground => value
                .as_bool()
                .map(i64::from)
                .ok_or_else(|| ControlError::bad_request(format!("`{name}` must be true or false"))),
            PerfField::FpsCap => number(|n| (10..=60).contains(&n), "10 to 60"),
            PerfField::MemoryLimitMb => number(|n| n == 0 || (512..=65_536).contains(&n), "0 (off) or 512 to 65536"),
            PerfField::WarnMb => number(|n| n == 0 || (256..=65_536).contains(&n), "0 (off) or 256 to 65536"),
        }
    }

    pub fn json(self, value: i64) -> Value {
        let choice = |all: &[&str]| usize::try_from(value).ok().and_then(|i| all.get(i).copied()).into();
        match self {
            PerfField::RenderScale => choice(&RENDER_SCALES),
            PerfField::LagPreset => choice(&LAG_PRESETS),
            PerfField::SlowInBackground => json!(value != 0),
            _ => json!(value),
        }
    }
}

const NOT_HELD: i64 = -1;

/// Who holds a setting, and which of their holds it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Holder {
    session: u64,
    serial: u64,
}

/// What one `PerfHolds::hold` put in place, and what was there before (`PerfHolds::undo`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PerfBefore {
    serial: u64,
    before: Vec<(PerfField, Option<Holder>, i64)>,
}

/// Performance settings kept at a value by control connections. Read without a lock (the
/// window asks for the render scale on every frame); never saved.
pub struct PerfHolds {
    values: [AtomicI64; PerfField::ALL.len()],
    book: Mutex<HoldBook>,
}

struct HoldBook {
    by: [Option<Holder>; PerfField::ALL.len()],
    last_serial: u64,
    /// What the owner took back by hand, and from which connection.
    taken_back: Vec<(PerfField, u64)>,
}

impl Default for PerfHolds {
    fn default() -> Self {
        Self::new()
    }
}

impl PerfHolds {
    pub const fn new() -> Self {
        Self {
            values: [const { AtomicI64::new(NOT_HELD) }; PerfField::ALL.len()],
            book: Mutex::new(HoldBook { by: [None; PerfField::ALL.len()], last_serial: 0, taken_back: Vec::new() }),
        }
    }

    pub fn value(&self, field: PerfField) -> Option<i64> {
        Some(self.values[field as usize].load(Ordering::Relaxed)).filter(|v| *v != NOT_HELD)
    }

    /// Holds all of `values` for `session`, or none. The answer takes it back.
    pub fn hold(&self, session: u64, values: &[(PerfField, i64)]) -> Result<PerfBefore, HoldRefusal> {
        let mut book = self.book.lock();
        for (field, _) in values {
            if book.by[*field as usize].is_some_and(|by| by.session != session) {
                return Err(HoldRefusal::Taken(field.name()));
            }
            if book.taken_back.contains(&(*field, session)) {
                return Err(HoldRefusal::OwnersChoice(field.name()));
            }
        }
        book.last_serial += 1;
        let serial = book.last_serial;
        let before = values
            .iter()
            .map(|(field, _)| {
                let i = *field as usize;
                (*field, book.by[i], self.values[i].load(Ordering::Relaxed))
            })
            .collect();
        for (field, value) in values {
            book.by[*field as usize] = Some(Holder { session, serial });
            self.values[*field as usize].store(*value, Ordering::Relaxed);
        }
        Ok(PerfBefore { serial, before })
    }

    /// Takes one `hold` back: what was held before it is held again. A hold that ended or was
    /// replaced since is left as it is.
    pub fn undo(&self, undo: &PerfBefore) {
        let mut book = self.book.lock();
        for (field, by, value) in &undo.before {
            let i = *field as usize;
            if book.by[i].is_some_and(|now| now.serial == undo.serial) {
                book.by[i] = *by;
                self.values[i].store(*value, Ordering::Relaxed);
            }
        }
    }

    /// Ends `session`'s holds on `fields` (`None`: all); returns what was released.
    pub fn release(&self, session: u64, fields: Option<&[PerfField]>) -> Vec<PerfField> {
        let mut book = self.book.lock();
        let ended: Vec<PerfField> = PerfField::ALL
            .into_iter()
            .filter(|f| book.by[*f as usize].is_some_and(|by| by.session == session) && fields.is_none_or(|only| only.contains(f)))
            .collect();
        for field in &ended {
            book.by[*field as usize] = None;
            self.values[*field as usize].store(NOT_HELD, Ordering::Relaxed);
        }
        ended
    }

    /// The owner set `field` by hand: it is held by nobody any more.
    pub fn owner_set(&self, field: PerfField) {
        let mut book = self.book.lock();
        if let Some(session) = book.by[field as usize].take() {
            book.taken_back.push((field, session.session));
            self.values[field as usize].store(NOT_HELD, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(pictures: u32, render_ms: f64) -> Sample {
        Sample {
            secs: 1.0,
            game_frames: 24,
            pictures,
            presents: pictures,
            render_ms_sum: render_ms * f64::from(pictures),
            render_ms_max: render_ms * 2.0,
            slow_pictures: 1,
            counts: vec![("passes", pictures * 5)],
            memory_mb: 900,
            ..Sample::default()
        }
    }

    #[test]
    fn a_read_sums_up_only_the_seconds_asked_for_and_the_log_is_capped() {
        let log = PerfLog::default();
        let start = Instant::now();
        for i in 0..200u64 {
            log.push(start + Duration::from_secs(i), sample(if i < 190 { 60 } else { 20 }, 4.0));
        }
        let now = start + Duration::from_secs(199);
        let ten = log.read(10, now);
        assert_eq!(ten["samples"], 10);
        assert_eq!(ten["drawn_fps"], 20.0);
        assert_eq!(ten["game_fps"], 24.0);
        assert_eq!(ten["render_ms"]["average"], 4.0);
        assert_eq!(ten["render_ms"]["max"], 8.0);
        assert_eq!(ten["slow_renders"], 10);
        assert_eq!(ten["per_picture"]["passes"], 5.0);
        assert_eq!(log.read(10_000, now)["samples"], SAMPLES_KEPT);
    }

    #[test]
    fn an_empty_log_reads_as_nothing_known() {
        let v = PerfLog::default().read(10, Instant::now());
        assert_eq!(v["samples"], 0);
        assert!(v["drawn_fps"].is_null() && v["memory_mb"].is_null() && v["render_ms"]["average"].is_null());
    }

    #[test]
    fn a_measurement_finds_the_slow_pictures_and_what_came_on() {
        let log = PerfLog::default();
        let start = Instant::now();
        let id = log.begin(start).unwrap();
        // 199 gaps of 10 ms and one of 210.
        let mut at = start;
        log.picture(at, 3.0);
        for i in 0..200 {
            at += Duration::from_millis(if i == 100 { 210 } else { 10 });
            log.picture(at, 3.0);
        }
        log.set_pace(Pace { lag_killer: true, ..Pace::default() });
        log.set_pace(Pace::default());
        let v = log.end(id).unwrap().json(at);
        assert_eq!(v["pictures"], 201);
        assert_eq!(v["gap_ms"]["median"], 10.0);
        assert_eq!(v["gap_ms"]["average"], 11.0);
        assert_eq!(v["gap_ms"]["worst_1_percent"], 110.0);
        assert_eq!(v["gap_ms"]["worst"], 210.0);
        assert_eq!(v["pace_seen"]["lag_killer"], true, "it came on for a moment");
        assert_eq!(v["pace_seen"]["window_hidden"], false);
        assert_eq!(log.active.load(Ordering::Acquire), 0);
    }

    #[test]
    fn measurements_are_limited_and_stop_when_asked() {
        let log = PerfLog::default();
        for _ in 0..MEASURES_AT_ONCE {
            log.begin(Instant::now()).unwrap();
        }
        let run = AtomicBool::new(true);
        assert_eq!(log.measure(Duration::from_secs(1), &run).unwrap_err().code, ErrorCode::Busy);
        let log = PerfLog::default();
        let began = Instant::now();
        let stopped = log.measure(Duration::from_secs(30), &AtomicBool::new(false));
        assert_eq!(stopped.unwrap_err().code, ErrorCode::Cancelled);
        assert!(began.elapsed() < Duration::from_secs(5));
        let none = log.measure(Duration::from_millis(30), &run).unwrap();
        assert_eq!(none["pictures"], 0);
        assert!(none["gap_ms"]["worst"].is_null());
    }

    #[test]
    fn performance_holds_end_with_their_connection_or_the_owner() {
        let holds = PerfHolds::new();
        holds.hold(1, &[(PerfField::RenderScale, 0), (PerfField::WarnMb, 0)]).unwrap();
        assert_eq!(holds.value(PerfField::RenderScale), Some(0));
        assert_eq!(
            holds.hold(2, &[(PerfField::FpsCap, 30), (PerfField::WarnMb, 512)]),
            Err(HoldRefusal::Taken("warn_mb"))
        );
        assert_eq!(holds.value(PerfField::FpsCap), None, "all or nothing");
        holds.owner_set(PerfField::WarnMb);
        assert_eq!(holds.value(PerfField::WarnMb), None);
        assert_eq!(holds.hold(1, &[(PerfField::WarnMb, 0)]), Err(HoldRefusal::OwnersChoice("warn_mb")));
        assert!(holds.release(2, None).is_empty());
        // Taking one request back leaves the holds from before it.
        let before = holds.hold(1, &[(PerfField::RenderScale, 2), (PerfField::FpsCap, 30)]).unwrap();
        holds.undo(&before);
        assert_eq!((holds.value(PerfField::RenderScale), holds.value(PerfField::FpsCap)), (Some(0), None));
        // Nor does it touch a later one.
        let before = holds.hold(1, &[(PerfField::RenderScale, 1)]).unwrap();
        holds.hold(1, &[(PerfField::RenderScale, 2)]).unwrap();
        holds.undo(&before);
        assert_eq!(holds.value(PerfField::RenderScale), Some(2));
        assert_eq!(holds.release(1, None), [PerfField::RenderScale]);
        assert_eq!(holds.value(PerfField::RenderScale), None);
        holds.undo(&before);
        assert_eq!(holds.value(PerfField::RenderScale), None, "an ended hold does not come back");
        assert_eq!(
            holds.hold(1, &[(PerfField::WarnMb, 0)]),
            Err(HoldRefusal::OwnersChoice("warn_mb")),
            "releasing does not get around the owner"
        );
    }

    #[test]
    fn setting_values_are_checked_and_read_back_the_same() {
        for (field, good, bad) in [
            (PerfField::RenderScale, json!("fast"), json!("tiny")),
            (PerfField::LagPreset, json!("low"), json!(2)),
            (PerfField::FpsCap, json!(30), json!(5)),
            (PerfField::SlowInBackground, json!(false), json!("no")),
            (PerfField::MemoryLimitMb, json!(0), json!(100)),
            (PerfField::WarnMb, json!(1536), json!(-1)),
        ] {
            assert_eq!(field.json(field.parse(&good).unwrap()), good);
            assert!(field.parse(&bad).is_err(), "{}", field.name());
            assert_eq!(PerfField::from_name(field.name()), Some(field));
        }
    }
}
