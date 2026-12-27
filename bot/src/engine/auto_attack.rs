//! Standalone Auto Attack loop toggled directly from the top navigation bar.
//! Integrates `AntiCounterHandler` (pauses combat during Counter Attack) and only casts
//! skills when an active monster target exists.

use crate::Bot;
use crate::host::FlashArg;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

/// RAII guard that temporarily pauses the Auto Attack loop while held.
pub struct AutoAttackPauseGuard {
    pause_count: Arc<AtomicUsize>,
}

impl Drop for AutoAttackPauseGuard {
    fn drop(&mut self) {
        self.pause_count.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Default)]
pub struct AutoAttack {
    running: Arc<AtomicBool>,
    pause_count: Arc<AtomicUsize>,
    /// Which start is the current one. A loop belongs to one start: stopping and starting
    /// again before the old loop saw the stop (it may be in the middle of a Flash call) used
    /// to leave both loops running, attacking twice as often.
    generation: Arc<AtomicU64>,
}

impl AutoAttack {
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Temporarily pauses Auto Attack if it is currently running, resuming when the returned guard is dropped.
    pub fn pause_guard(&self) -> Option<AutoAttackPauseGuard> {
        if !self.is_running() {
            return None;
        }
        self.pause_count.fetch_add(1, Ordering::AcqRel);
        Some(AutoAttackPauseGuard {
            pause_count: self.pause_count.clone(),
        })
    }

    pub fn toggle(&self, bot: Arc<Bot>) {
        if self.is_running() {
            self.stop(bot);
        } else {
            self.start(bot);
        }
    }

    pub fn start(&self, bot: Arc<Bot>) {
        if !bot.is_logged_in() {
            return;
        }
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        bot.anti_counter.reset();
        bot.spawn_flash_action("setInfiniteRange", vec![FlashArg::from(true)]);
        let running = self.running.clone();
        let pause_count = self.pause_count.clone();
        let generation = self.generation.clone();
        let mine = generation.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = crate::clock::Builder::new()
            .name("grimlite-auto-attack".into())
            .spawn(move || {
                let current = || generation.load(Ordering::Acquire) == mine;
                let alive = || running.load(Ordering::Acquire) && current();
                bot.logs.push_debug("[Auto Attack] Started");
                while alive() {
                    if !bot.is_logged_in() {
                        running.store(false, Ordering::Release);
                        bot.anti_counter.reset();
                        bot.logs.push_debug("[Auto Attack] Stopped (logged out)");
                        return;
                    }

                    if pause_count.load(Ordering::Acquire) > 0 {
                        sleep_step(50, &alive);
                        continue;
                    }

                    if let Some(flash) = bot.flash() {
                        // Pause completely while monster's Counter Attack aura is active
                        if bot.anti_counter.is_paused() {
                            if flash.call_bool("hasTarget", &[]).unwrap_or(false) {
                                let _ = flash.call_bool("cancelTarget", &[]);
                            }
                            sleep_step(100, &alive);
                            continue;
                        }

                        // A heal or buff skill can leave the player targeting themselves, and
                        // then no skill reaches a monster: drop that target first.
                        if crate::engine::world::targets_self(&bot.state) {
                            let _ = flash.call_bool("cancelTarget", &[]);
                            sleep_step(50, &alive);
                            continue;
                        }

                        // Acquire a target first; never spam skills if no monster is targeted
                        let mut has_target = flash.call_bool("hasTarget", &[]).unwrap_or(false);
                        if !has_target {
                            let attacked = flash
                                .call_bool("attackMonster", &[FlashArg::from("*")])
                                .unwrap_or(false);
                            if attacked {
                                has_target = flash.call_bool("hasTarget", &[]).unwrap_or(false);
                            }
                        }

                        if has_target {
                            crate::commands::combat::cast_smart_skill(
                                &flash,
                                &bot.smart_combat,
                                &bot.smart_combat_store,
                                crate::engine::world::counter_attack(&bot).is_some(),
                            );
                        }
                    }

                    sleep_step(100, &alive);
                }
                // A newer start owns the loop now (and has reset the anti-counter itself).
                if current() {
                    bot.anti_counter.reset();
                    bot.logs.push_debug("[Auto Attack] Stopped");
                }
            });
    }

    pub fn stop(&self, bot: Arc<Bot>) {
        if self.running.swap(false, Ordering::AcqRel) {
            bot.anti_counter.reset();
            bot.spawn_flash_action("cancelTarget", vec![]);
            // Starting turned infinite range on; give back the owner's own choice. The maid
            // turns it on for itself and may still be running.
            if !bot.options.get().infinite_range && !bot.maid.is_running() {
                bot.spawn_flash_action("setInfiniteRange", vec![FlashArg::from(false)]);
            }
        }
    }

    pub fn stop_on_logout(&self, bot: &Bot) {
        if self.running.swap(false, Ordering::AcqRel) {
            bot.anti_counter.reset();
            bot.logs.push_debug("[Auto Attack] Stopped (logged out)");
        }
    }
}

fn sleep_step(ms: u64, alive: &dyn Fn() -> bool) {
    let mut slept = 0u64;
    while slept < ms && alive() {
        let step = (ms - slept).min(50);
        crate::clock::sleep(Duration::from_millis(step));
        slept += step;
    }
}
