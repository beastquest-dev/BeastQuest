//! How fast a `.gbot` run may send. Every number is here, from
//! `docs/skua-behavior/ACCOUNT-SAFETY.md` section 2, with the clock the command steps wait on.
//!
//! A gap counts from the last send: it is kept as "not before", so a Bot Delay or a Delay step
//! that already passed is part of it, and no step waits twice.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The numbers, in milliseconds unless the name says otherwise.
pub mod ms {
    /// After a raw packet (rank 5).
    pub const AFTER_RAW_PACKET: u64 = 2_000;
    /// After a raw skill packet (rank 5).
    pub const AFTER_SKILL_PACKET: u64 = 700;
    /// Longest wait for a quest to show as accepted or turned in (rank 7).
    pub const QUEST_ANSWER: u64 = 3_000;
    /// Pause before asking for a quest again (rank 7).
    pub const QUEST_AGAIN: u64 = 800;
    /// Most times one accept is sent (rank 7).
    pub const QUEST_TRIES: usize = 4;
    /// Wait first when still in a fight at a turn-in (rank 7).
    pub const FIGHT_BEFORE_TURN_IN: u64 = 2_500;
    /// Longest wait for a purchase to reach the bag (rank 8).
    pub const BUY_ANSWER: u64 = 3_000;
    /// Longest wait for a sold stack to shrink (rank 8).
    pub const SALE_ANSWER: u64 = 5_000;
    /// Longest wait for a shop to open (rank 8).
    pub const SHOP_OPEN: u64 = 5_000;
    /// Longest wait for one item to reach or leave the bank (rank 9).
    pub const BANK_MOVE: u64 = 3_000;
    /// The client downloads the whole bank over the web, once for each login.
    pub const BANK_LOAD: u64 = 10_000;
    /// Pause between two items of a bank list (rank 9).
    pub const BANK_NEXT: u64 = 70;
    /// Pause before the second try of a bank move (rank 9).
    pub const BANK_AGAIN: u64 = 800;
    /// Pause after a map change that failed (rank 10).
    pub const MAP_FAILED: u64 = 800;
    /// Least time between a `.gbot` run's cell jumps (rank 10).
    pub const CELL_JUMP: u64 = 800;
    /// Least time from the last map item or map change to a map item (rank 13).
    pub const MAP_ITEM_BEFORE: u64 = 800;
    /// Kept after a map item, as before (rank 13).
    pub const MAP_ITEM_AFTER: u64 = 1_500;
    /// Least time between two drop requests (rank 4).
    pub const DROP_GAP: u64 = 1_000;
    /// How long one drop request may go unanswered (rank 4).
    pub const DROP_ANSWER: u64 = 3_000;
    /// The most a file's Drop Delay adds (rank 4).
    pub const DROP_DELAY_MAX: u64 = 3_000;
}

/// Longest single sleep, so Stop ends a wait at once.
const SLICE_MS: u64 = 50;

/// Time as the command steps see it.
pub trait PaceClock: Send + Sync {
    /// Milliseconds since some fixed start.
    fn now_ms(&self) -> u64;
    fn sleep_ms(&self, ms: u64);
}

struct SystemClock(Instant);

impl PaceClock for SystemClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(crate::clock::since(self.0).as_millis()).unwrap_or(u64::MAX)
    }

    fn sleep_ms(&self, ms: u64) {
        crate::clock::sleep(Duration::from_millis(ms));
    }
}

/// Whether a raw packet casts a skill, which gets the shorter gap.
fn is_skill_packet(packet: &str) -> bool {
    packet.contains("%gar%")
}

fn packet_floor(packet: &str) -> u64 {
    if is_skill_packet(packet) { ms::AFTER_SKILL_PACKET } else { ms::AFTER_RAW_PACKET }
}

/// One tab's pacing: it outlives a run, so stopping and starting again cannot skip a gap.
pub struct Pace {
    clock: Mutex<Arc<dyn PaceClock>>,
    /// Nothing may be sent before this.
    not_before: Mutex<u64>,
    /// No map item before this.
    map_item_after: Mutex<u64>,
}

impl Default for Pace {
    fn default() -> Self {
        Self { clock: Mutex::new(Arc::new(SystemClock(crate::clock::now()))), not_before: Mutex::new(0), map_item_after: Mutex::new(0) }
    }
}

impl Pace {
    pub fn now_ms(&self) -> u64 {
        self.clock().now_ms()
    }

    fn clock(&self) -> Arc<dyn PaceClock> {
        self.clock.lock().clone()
    }

    #[cfg(test)]
    pub(crate) fn set_clock(&self, clock: Arc<dyn PaceClock>) {
        *self.clock.lock() = clock;
    }

    /// Waits `ms`, or until the run stops.
    pub fn sleep(&self, ms: u64, running: &AtomicBool) {
        let clock = self.clock();
        let end = clock.now_ms().saturating_add(ms);
        while running.load(Ordering::Acquire) {
            let left = end.saturating_sub(clock.now_ms());
            if left == 0 {
                break;
            }
            clock.sleep_ms(left.min(SLICE_MS));
        }
    }

    /// Records a send that nothing else may follow for `gap` ms.
    pub fn hold(&self, gap: u64) {
        let until = self.now_ms().saturating_add(gap);
        let mut not_before = self.not_before.lock();
        *not_before = (*not_before).max(until);
    }

    /// Records a raw packet just sent: its floor, or the file's own delay when longer.
    pub fn raw_packet_sent(&self, packet: &str, own_ms: u64) {
        self.hold(packet_floor(packet).max(own_ms));
    }

    /// Waits for the turn to send `packet` and takes it, so two callers at once go out one gap
    /// apart. A caller that stops while waiting answers false and leaves the gap as it was.
    pub fn wait_turn(&self, packet: &str, running: &AtomicBool) -> bool {
        loop {
            let now = self.now_ms();
            {
                let mut not_before = self.not_before.lock();
                if *not_before <= now {
                    *not_before = now.saturating_add(packet_floor(packet));
                    return true;
                }
            }
            if !running.load(Ordering::Acquire) {
                return false;
            }
            self.wait(running);
        }
    }

    /// Milliseconds until something may be sent.
    pub fn left(&self) -> u64 {
        self.not_before.lock().saturating_sub(self.now_ms())
    }

    /// Notes a map item or a map change: the next map item keeps its distance from it.
    pub fn map_settling(&self) {
        let until = self.now_ms().saturating_add(ms::MAP_ITEM_BEFORE);
        *self.map_item_after.lock() = until;
    }

    /// Waits out what is left since the last map item or map change.
    pub fn wait_for_map_item(&self, running: &AtomicBool) {
        let until = *self.map_item_after.lock();
        self.sleep(until.saturating_sub(self.now_ms()), running);
    }

    /// Waits until something may be sent, or the run stops.
    pub fn wait(&self, running: &AtomicBool) {
        let left = self.left();
        if left > 0 {
            self.sleep(left, running);
        }
    }
}

/// What the bag looked like: how many items it held and how many slots it has.
pub type Bag = (usize, i32);

/// A tab's drop requests, one at a time (rank 4): a drop is asked for once and left until the
/// game answers. One it did not give waits until the bag changes.
#[derive(Default)]
pub struct DropAsks {
    /// The request with no answer yet: drop ID and when it went out.
    asked: Option<(i32, u64)>,
    last_at: Option<u64>,
    /// When each waiting drop was first seen, for the file's Drop Delay.
    seen: HashMap<i32, u64>,
    /// Drops the game did not give, with the bag as it was then.
    held: HashMap<i32, Bag>,
}

impl DropAsks {
    /// The drop to ask for now, out of `wanted` (what this caller may ask for). What is
    /// remembered is kept by `waiting`, every drop still to be taken, so one caller's short list
    /// never makes another's refused drop look new.
    pub fn next(&mut self, wanted: &[i32], waiting: &[i32], bag: Bag, delay_ms: u64, now: u64) -> Option<i32> {
        let delay = delay_ms.min(ms::DROP_DELAY_MAX);
        self.seen.retain(|id, _| waiting.contains(id));
        self.held.retain(|id, was| *was == bag && waiting.contains(id));
        for id in wanted {
            self.seen.entry(*id).or_insert(now);
        }
        if let Some((id, at)) = self.asked {
            if waiting.contains(&id) {
                if now.saturating_sub(at) < ms::DROP_ANSWER {
                    return None;
                }
                self.held.insert(id, bag);
            }
            self.asked = None;
        }
        if self.last_at.is_some_and(|at| now.saturating_sub(at) < ms::DROP_GAP) {
            return None;
        }
        let id = wanted
            .iter()
            .copied()
            .find(|id| !self.held.contains_key(id) && now.saturating_sub(self.seen[id]) >= delay)?;
        self.asked = Some((id, now));
        self.last_at = Some(now);
        Some(id)
    }

    /// The game gave this drop: the next one of the same item is a new drop, however soon it falls.
    pub fn given(&mut self, id: i32) {
        self.asked.take_if(|(asked, _)| *asked == id);
        self.seen.remove(&id);
        self.held.remove(&id);
    }

    /// Whether the game did not give this drop and it now waits for the bag to change.
    pub fn is_held(&self, id: i32) -> bool {
        self.held.contains_key(&id)
    }
}

/// A made-up clock: a sleep moves time forward and returns at once.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct FakeClock(pub std::sync::atomic::AtomicU64);

#[cfg(test)]
impl PaceClock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    fn sleep_ms(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
        std::thread::yield_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_is_asked_once_and_an_ignored_one_waits_for_the_bag_to_change() {
        let mut asks = DropAsks::default();
        let bag = (5, 30);
        assert_eq!(asks.next(&[1, 2], &[1, 2], bag, 0, 0), Some(1));
        assert_eq!(asks.next(&[1, 2], &[1, 2], bag, 0, 2_999), None, "one request at a time");
        assert_eq!(asks.next(&[2], &[2], bag, 0, 3_000), Some(2), "1 was answered");
        assert_eq!(asks.next(&[2, 3], &[2, 3], bag, 0, 6_000), Some(3), "2 was not, so it waits");
        assert!(asks.is_held(2));
        assert_eq!(asks.next(&[2], &[2], bag, 0, 60_000), None, "never again with the same bag");
        assert_eq!(asks.next(&[2], &[2], (4, 30), 0, 61_000), Some(2), "the bag changed");

        let mut asks = DropAsks::default();
        assert_eq!(asks.next(&[1], &[1], bag, 9_000, 0), None, "Drop Delay, at most 3 s");
        assert_eq!(asks.next(&[1], &[1], bag, 9_000, 2_999), None);
        assert_eq!(asks.next(&[1], &[1], bag, 9_000, 3_000), Some(1));
        assert_eq!(asks.next(&[2], &[2], bag, 0, 3_500), None, "1 s between requests");
        assert_eq!(asks.next(&[2], &[2], bag, 0, 4_000), Some(2));
    }

    /// A farmed item falls again right after it was picked up. That is a new drop, not a refusal.
    #[test]
    fn an_item_that_falls_again_after_it_was_given_is_asked_for_again() {
        let mut asks = DropAsks::default();
        let bag = (5, 30);
        assert_eq!(asks.next(&[1], &[1], bag, 0, 0), Some(1));
        asks.given(1);
        assert_eq!(asks.next(&[1], &[1], bag, 0, 500), None, "still 1 s between requests");
        assert_eq!(asks.next(&[1], &[1], bag, 0, 1_000), Some(1));
        asks.given(2);
        assert_eq!(asks.next(&[1], &[1], bag, 0, 4_000), None, "1 got no answer this time");
        assert!(asks.is_held(1));
    }

    #[test]
    fn a_map_item_counts_from_the_last_one_or_the_map_change() {
        let pace = Pace::default();
        let clock = Arc::new(FakeClock(Default::default()));
        pace.set_clock(clock.clone());
        let running = AtomicBool::new(true);
        pace.map_settling();
        pace.wait_for_map_item(&running);
        assert_eq!(clock.now_ms(), 800);
        pace.map_settling();
        pace.sleep(ms::MAP_ITEM_AFTER, &running);
        pace.wait_for_map_item(&running);
        assert_eq!(clock.now_ms(), 2_300, "nothing added after the 1.5 s");
    }

    #[test]
    fn a_gap_counts_from_the_send_and_a_longer_one_wins() {
        let pace = Pace::default();
        let clock = Arc::new(FakeClock::default());
        pace.set_clock(clock.clone());
        let running = AtomicBool::new(true);

        pace.raw_packet_sent("%xt%zm%x%", 0);
        pace.sleep(500, &running); // a Bot Delay
        pace.wait(&running);
        assert_eq!(clock.now_ms(), 2_000, "the Bot Delay was part of the gap");

        pace.raw_packet_sent("%xt%zm%gar%1%", 0);
        assert_eq!(pace.left(), 700);
        pace.wait(&running);
        pace.raw_packet_sent("%xt%zm%x%", 3_500);
        assert_eq!(pace.left(), 3_500, "the file's longer delay wins");
        pace.hold(10);
        assert_eq!(pace.left(), 3_500, "a shorter hold never shortens a gap");

        running.store(false, Ordering::Release);
        let before = clock.now_ms();
        pace.wait(&running);
        assert_eq!(clock.now_ms(), before, "Stop ends a wait at once");
    }
}
