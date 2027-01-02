//! Maid Remake runtime engine: follow/chase, combat rotation, safe skill, stop-attack + buff,
//! attack priority, class preset special combos, Ultra Boss extras (Auto Potion, Enrage, Gramiel),
//! and taunt cycle execution.

use super::config::{
    LockedMapEntry, MaidConfig, MaidPreset, SpecialAnimTrigger, TriggerParity, UltraBossMode,
    parse_locked_map_entries,
};
use crate::Bot;
use crate::flash::Flash;
use crate::host::FlashArg;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const AUTO_POTIONS: &[&str] = &[
    "Felicitous Philtre",
    "Potent Malice Potion",
    "Potent Honor Potion",
];

/// Lightweight snapshot read by the UI every frame without holding locks.
#[derive(Clone, Debug, Default)]
pub struct MaidRuntimeSnapshot {
    pub running: bool,
    pub unfollow: bool,
    pub stop_attack: bool,
    pub on_pause: bool,
    pub stop_attack_elapsed_secs: Option<u64>,
    pub goto_fail_count: u32,
    pub loaded_config_name: String,
}

pub struct MaidEngine {
    config: RwLock<MaidConfig>,
    loaded_config_name: RwLock<String>,
    /// The player the owner named in "Who to follow": the only one whose party invitation is
    /// accepted and whose party commands are obeyed (`network::handlers::maid::party`). A
    /// leader's `.target` moves the follow target only, never this name, so a leader cannot
    /// hand the character to a player the owner did not name.
    leader: RwLock<String>,

    running: AtomicBool,
    run_id: AtomicU64,
    unfollow: AtomicBool,
    stop_attack: AtomicBool,
    on_pause: AtomicBool,
    force_skill: AtomicBool,
    balance_crystal: AtomicBool,

    stop_attack_since: RwLock<Option<Instant>>,
    lock_target: RwLock<Option<String>>,
    last_cell: RwLock<String>,
    last_map: RwLock<String>,

    alt_map_index: AtomicUsize,
    goto_fail_count: AtomicU32,
    sun_convergence_count: AtomicU32,
    moon_convergence_count: AtomicU32,
    starfire_count: AtomicU32,
    crystal_count: AtomicU32,
    special_msg_counts: RwLock<HashMap<String, u32>>,
    counter_paused: AtomicBool,
}

impl Default for MaidEngine {
    fn default() -> Self {
        Self {
            config: RwLock::new(MaidConfig::default()),
            loaded_config_name: RwLock::new(String::new()),
            leader: RwLock::new(String::new()),
            running: AtomicBool::new(false),
            run_id: AtomicU64::new(0),
            unfollow: AtomicBool::new(false),
            stop_attack: AtomicBool::new(false),
            on_pause: AtomicBool::new(false),
            force_skill: AtomicBool::new(false),
            balance_crystal: AtomicBool::new(false),
            stop_attack_since: RwLock::new(None),
            lock_target: RwLock::new(None),
            last_cell: RwLock::new(String::new()),
            last_map: RwLock::new(String::new()),
            alt_map_index: AtomicUsize::new(0),
            goto_fail_count: AtomicU32::new(0),
            sun_convergence_count: AtomicU32::new(0),
            moon_convergence_count: AtomicU32::new(0),
            starfire_count: AtomicU32::new(0),
            crystal_count: AtomicU32::new(0),
            special_msg_counts: RwLock::new(HashMap::new()),
            counter_paused: AtomicBool::new(false),
        }
    }
}

impl MaidEngine {
    pub fn config(&self) -> MaidConfig {
        self.config.read().clone()
    }

    /// Returns the configured follow target without cloning the full config.
    pub fn follow_target(&self) -> String {
        self.config.read().target.clone()
    }

    /// Cheap check for the global quick-hotkey flag.
    pub fn global_hotkey_enabled(&self) -> bool {
        self.config.read().global_hotkey
    }

    /// Writes every setting but who to follow (the Follower window does this on every edit).
    /// The follow target and the leader stay as they are, whatever `cfg.target` holds: the
    /// window writes back a config it read earlier, whose target a leader's `.target` may have
    /// set or moved since, so a target that arrives here never names anyone. Who to follow
    /// changes only when the owner names it ([`Self::set_config_naming_target`]), when the owner
    /// loads a file ([`Self::load_json_file`]), or at the leader's `.target`
    /// ([`Self::set_follow_target`], which leaves the leader as it is).
    pub fn set_config(&self, cfg: MaidConfig) {
        let mut guard = self.config.write();
        let target = std::mem::take(&mut guard.target);
        *guard = MaidConfig { target, ..cfg };
    }

    /// Writes the whole config with the target the owner just named in "Who to follow" (typed,
    /// picked from the players list, or Me): that name becomes the follow target and the leader,
    /// even when it is the name a leader's `.target` already set.
    pub fn set_config_naming_target(&self, cfg: MaidConfig) {
        let mut guard = self.config.write();
        *self.leader.write() = cfg.target.trim().to_string();
        *guard = cfg;
    }

    /// The player the owner named to follow, the only one whose party invitation and party
    /// commands count. Empty when the owner named no one.
    pub fn leader(&self) -> String {
        self.leader.read().clone()
    }

    /// The config as a file holds it: its target is the leader the owner named, never a
    /// follow target a leader's `.target` set, because loading a file names its target as the
    /// leader. With no leader named the target is written as it is (no leader means no
    /// `.target` was obeyed).
    pub fn config_for_file(&self) -> MaidConfig {
        let mut cfg = self.config.read().clone();
        let leader = self.leader.read();
        if !leader.is_empty() {
            cfg.target = leader.clone();
        }
        cfg
    }

    /// The Follower's own party commands switch (`PartyCmd`, on by default).
    pub fn party_commands_on(&self) -> bool {
        self.config.read().party_cmd
    }

    /// Moves the follow target at the leader's `.target`; the leader stays who the owner named.
    pub fn set_follow_target(&self, name: &str) {
        self.config.write().target = name.to_string();
    }

    #[cfg(test)]
    pub(crate) fn set_running_for_test(&self, on: bool) {
        self.running.store(on, Ordering::Release);
    }

    pub fn update_config(&self, f: impl FnOnce(&mut MaidConfig)) {
        let mut guard = self.config.write();
        f(&mut guard);
    }

    pub fn apply_preset(&self, preset: MaidPreset) {
        let mut guard = self.config.write();
        preset.apply_to(&mut guard);
    }

    pub fn load_json_file(&self, path: &Path) -> Result<String, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("read error: {e}"))?;
        let cfg = MaidConfig::from_json(&raw)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("maid.json")
            .to_string();
        // Loading a file is the owner's act: its target is the leader (a file this app saved
        // holds the leader there, see `config_for_file`).
        self.set_config_naming_target(cfg);
        *self.loaded_config_name.write() = name.clone();
        Ok(name)
    }

    /// Loads an externally imported/shared Maid JSON without naming its `Target` as the trusted
    /// party leader. Returns the loaded filename and any suggested `Target` name for the owner
    /// to confirm explicitly.
    pub fn load_imported_json_file(&self, path: &Path) -> Result<(String, Option<String>), String> {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("read error: {e}"))?;
        let mut cfg = MaidConfig::from_json(&raw)?;
        let suggested = {
            let trimmed = cfg.target.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        cfg.target.clear();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("maid.json")
            .to_string();
        self.set_config(cfg);
        *self.loaded_config_name.write() = name.clone();
        Ok((name, suggested))
    }

    pub fn save_json_file(&self, path: &Path) -> Result<String, String> {
        let cfg = self.config_for_file();
        let json = cfg.to_json_pretty()?;
        std::fs::write(path, json).map_err(|e| format!("write error: {e}"))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("maid.json")
            .to_string();
        *self.loaded_config_name.write() = name.clone();
        Ok(name)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn is_unfollow(&self) -> bool {
        self.unfollow.load(Ordering::Acquire)
    }

    pub fn is_stop_attack(&self) -> bool {
        self.stop_attack.load(Ordering::Acquire)
    }

    pub fn is_on_pause(&self) -> bool {
        self.on_pause.load(Ordering::Acquire)
    }

    pub fn set_unfollow(&self, on: bool) {
        self.unfollow.store(on, Ordering::Release);
    }

    pub fn toggle_unfollow(&self) {
        let next = !self.unfollow.load(Ordering::Acquire);
        self.unfollow.store(next, Ordering::Release);
    }

    pub fn set_stop_attack(&self, on: bool, bot: Option<&Arc<Bot>>) {
        let prev = self.stop_attack.swap(on, Ordering::AcqRel);
        if on {
            if !prev {
                *self.stop_attack_since.write() = Some(Instant::now());
            }
            if let Some(b) = bot {
                b.spawn_flash_action("cancelTarget", vec![]);
            }
        } else {
            *self.stop_attack_since.write() = None;
            self.counter_paused.store(false, Ordering::Release);
        }
    }

    pub fn toggle_stop_attack(&self, bot: &Arc<Bot>) {
        let next = !self.stop_attack.load(Ordering::Acquire);
        self.set_stop_attack(next, Some(bot));
    }

    pub fn pause_follow(&self) {
        self.on_pause.store(true, Ordering::Release);
    }

    pub fn resume_follow(&self) {
        self.on_pause.store(false, Ordering::Release);
    }

    pub fn trigger_force_skill(&self) {
        self.force_skill.store(true, Ordering::Release);
    }

    pub fn set_lock_target(&self, target: Option<String>) {
        *self.lock_target.write() = target;
    }

    pub fn reset_specials(&self) {
        self.force_skill.store(false, Ordering::Release);
        self.balance_crystal.store(false, Ordering::Release);
        self.sun_convergence_count.store(0, Ordering::Release);
        self.moon_convergence_count.store(0, Ordering::Release);
        self.starfire_count.store(0, Ordering::Release);
        self.crystal_count.store(0, Ordering::Release);
        self.special_msg_counts.write().clear();
        *self.lock_target.write() = None;
    }

    /// Resets special counters whenever the player moves to a different cell or map.
    pub fn sync_cell_state(&self, cell: &str, map: &str) {
        let mut last_c = self.last_cell.write();
        let mut last_m = self.last_map.write();
        let cell_changed = !last_c.is_empty() && !last_c.eq_ignore_ascii_case(cell);
        let map_changed = !last_m.is_empty() && !last_m.eq_ignore_ascii_case(map);
        if cell_changed || map_changed {
            self.reset_specials();
        }
        *last_c = cell.to_string();
        *last_m = map.to_string();
    }

    /// Evaluates P1 (Odd) / P2 (Even) alternation for Ultra Boss special anims messages
    /// (including Gramiel L1/L2 `mon_id == 2` and R1/R2 `mon_id == 3` crystal filtering).
    pub fn should_trigger_ultra_boss(
        &self,
        mode: UltraBossMode,
        msg_lower: &str,
        mon_id: i32,
    ) -> bool {
        let (needle, counter, want_odd, required_mon_id) = match mode {
            UltraBossMode::AscSolsticeP1 => ("sun converge", &self.sun_convergence_count, true, None),
            UltraBossMode::AscSolsticeP2 => ("sun converge", &self.sun_convergence_count, false, None),
            UltraBossMode::AscMidnightP1 => ("moon converge", &self.moon_convergence_count, true, None),
            UltraBossMode::AscMidnightP2 => ("moon converge", &self.moon_convergence_count, false, None),
            UltraBossMode::AstEmpyreanP1 => ("behold our starfire", &self.starfire_count, true, None),
            UltraBossMode::AstEmpyreanP2 => ("behold our starfire", &self.starfire_count, false, None),
            UltraBossMode::GramielL1 => ("shattering", &self.crystal_count, true, Some(2)),
            UltraBossMode::GramielL2 => ("shattering", &self.crystal_count, false, Some(2)),
            UltraBossMode::GramielR1 => ("shattering", &self.crystal_count, true, Some(3)),
            UltraBossMode::GramielR2 => ("shattering", &self.crystal_count, false, Some(3)),
            _ => return true,
        };
        if !msg_lower.contains(needle) {
            return true;
        }
        if let Some(expected_id) = required_mon_id
            && mon_id != expected_id
        {
            return false;
        }
        let count = counter.fetch_add(1, Ordering::AcqRel) + 1;
        if want_odd {
            count % 2 == 1
        } else {
            count % 2 == 0
        }
    }

    /// Evaluates a parsed Special Anims trigger (`|1` = Odd, `|2` = Even, or Ultra Boss mode).
    pub fn should_trigger_special_anim(
        &self,
        mode: UltraBossMode,
        trigger: &SpecialAnimTrigger,
        msg_lower: &str,
        mon_id: i32,
    ) -> bool {
        if msg_lower.contains("shattering") {
            let wrong_crystal = match mode {
                UltraBossMode::GramielL1 | UltraBossMode::GramielL2 => mon_id != 2,
                UltraBossMode::GramielR1 | UltraBossMode::GramielR2 => mon_id != 3,
                _ => false,
            };
            if wrong_crystal {
                return false;
            }
        }
        match trigger.parity {
            TriggerParity::Any => self.should_trigger_ultra_boss(mode, msg_lower, mon_id),
            TriggerParity::Odd | TriggerParity::Even => {
                let mut counts = self.special_msg_counts.write();
                let count = counts
                    .entry(trigger.text.clone())
                    .and_modify(|c| *c += 1)
                    .or_insert(1);
                match trigger.parity {
                    TriggerParity::Odd => *count % 2 == 1,
                    TriggerParity::Even => (*count).is_multiple_of(2),
                    TriggerParity::Any => unreachable!(),
                }
            }
        }
    }

    /// Handles a matched Special Anims message: syncs cell state, checks parity/Ultra Boss
    /// rules, targets the Gramiel crystal if applicable, and triggers `force_skill`.
    pub fn on_special_anim_matched(
        &self,
        bot: &Bot,
        cfg: &MaidConfig,
        trigger: &SpecialAnimTrigger,
        msg: &str,
        msg_lower: &str,
        mon_id: i32,
    ) {
        let snap = bot.player_snapshot();
        self.sync_cell_state(&snap.cell, &snap.map);
        let ultra = cfg.ultra_boss_mode();
        if self.should_trigger_special_anim(ultra, trigger, msg_lower, mon_id) {
            if ultra.is_gramiel()
                && msg_lower.contains("shattering")
                && (mon_id == 2 || mon_id == 3)
                && let Some(flash) = bot.flash()
            {
                let _ = flash.call_bool(
                    "attackMonsterByMonMapId",
                    &[FlashArg::from(mon_id)],
                );
            }
            self.trigger_force_skill();
            bot.logs
                .push_debug(format!("[Maid] Special anim matched `{msg}` -> force skill"));
        } else {
            bot.logs.push_debug(format!(
                "[Maid] Special anim matched `{msg}` -> skipped (waiting turn)"
            ));
        }
    }

    /// Triggers Maid's anti-counter pause (with 6s auto-resume safety timer, matching `MaidRemake.cs`).
    pub fn trigger_counter_pause(self: &Arc<Self>, bot: &Arc<Bot>, delay_ms: u64) {
        if self.counter_paused.swap(true, Ordering::AcqRel) {
            return;
        }
        let engine = Arc::clone(self);
        let bot = Arc::clone(bot);
        let _ = std::thread::Builder::new()
            .name("maid-anticounter".into())
            .spawn(move || {
                if delay_ms > 0 {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                }
                if !engine.is_running() || !engine.counter_paused.load(Ordering::Acquire) {
                    return;
                }
                engine.set_stop_attack(true, Some(&bot));
                bot.logs
                    .push_debug("[Maid] Counter attack detected -> Stop Attack");
                // Safety auto-resume after 6s if aura-- packet was missed
                for _ in 0..60 {
                    std::thread::sleep(Duration::from_millis(100));
                    if !engine.is_running() || !engine.counter_paused.load(Ordering::Acquire) {
                        return;
                    }
                }
                if engine.counter_paused.swap(false, Ordering::AcqRel) {
                    engine.set_stop_attack(false, None);
                    bot.logs
                        .push_debug("[Maid] Counter attack timeout -> Resumed");
                }
            });
    }

    /// Resumes from Maid's anti-counter pause on `Counter Attack` `aura--`.
    pub fn clear_counter_pause(&self, bot: &Arc<Bot>) {
        if self.counter_paused.swap(false, Ordering::AcqRel) {
            self.set_stop_attack(false, None);
            bot.logs
                .push_debug("[Maid] Counter attack ended -> Resumed");
        }
    }

    /// Temporarily locks target to `"Gramiel"` for 4 seconds on `"Gramiel attempts to drain"`.
    pub fn trigger_gramiel_drain_lock(self: &Arc<Self>, bot: &Arc<Bot>) {
        self.set_lock_target(Some("Gramiel".to_string()));
        bot.logs
            .push_debug("[Maid] Gramiel drain detected -> targeting Gramiel (4s)");
        let engine = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("maid-gramiel-lock".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs(4));
                engine.set_lock_target(None);
            });
    }

    /// Returns the next alternative map from `LockedZoneHandlerMaps` in round-robin order.
    pub fn next_locked_map(&self) -> Option<LockedMapEntry> {
        let maps = parse_locked_map_entries(&self.config.read().locked_zone_handler_maps);
        if maps.is_empty() {
            return None;
        }
        let idx = self.alt_map_index.fetch_add(1, Ordering::AcqRel) % maps.len();
        Some(maps[idx].clone())
    }

    pub fn snapshot(&self) -> MaidRuntimeSnapshot {
        let elapsed = self
            .stop_attack_since
            .read()
            .map(|t| t.elapsed().as_secs());
        MaidRuntimeSnapshot {
            running: self.is_running(),
            unfollow: self.is_unfollow(),
            stop_attack: self.is_stop_attack(),
            on_pause: self.is_on_pause(),
            stop_attack_elapsed_secs: elapsed,
            goto_fail_count: self.goto_fail_count.load(Ordering::Acquire),
            loaded_config_name: self.loaded_config_name.read().clone(),
        }
    }

    pub fn start(self: &Arc<Self>, bot: Arc<Bot>) {
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        let my_run_id = self.run_id.fetch_add(1, Ordering::AcqRel) + 1;
        self.reset_specials();
        self.goto_fail_count.store(0, Ordering::Release);
        self.on_pause.store(false, Ordering::Release);
        self.counter_paused.store(false, Ordering::Release);

        // Always enable Infinite Range once directly via Flash when Maid starts.
        bot.spawn_flash_action("setInfiniteRange", vec![FlashArg::from(true)]);

        bot.logs.push_debug("[Maid] Started");
        let engine = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("grimlite-maid".into())
            .spawn(move || engine.run_loop(bot, my_run_id));
    }

    pub fn stop(&self, bot: &Arc<Bot>) {
        if !self.running.swap(false, Ordering::AcqRel) {
            return;
        }
        self.run_id.fetch_add(1, Ordering::AcqRel);
        self.reset_specials();
        self.set_stop_attack(false, None);
        bot.spawn_flash_action("cancelTarget", vec![]);
        bot.logs.push_debug("[Maid] Stopped");
    }

    pub fn toggle(self: &Arc<Self>, bot: Arc<Bot>) {
        if self.is_running() {
            self.stop(&bot);
        } else {
            self.start(bot);
        }
    }

    fn run_loop(self: Arc<Self>, bot: Arc<Bot>, my_run_id: u64) {
        let mut skill_idx: usize = 0;
        let mut last_follow_check = Instant::now() - Duration::from_secs(10);
        let mut last_enrage_check = Instant::now() - Duration::from_secs(10);
        let mut last_potion_check = Instant::now() - Duration::from_secs(10);
        let mut initial_enrage_checked = false;

        while self.running.load(Ordering::Acquire) && self.run_id.load(Ordering::Acquire) == my_run_id
        {
            let cfg = self.config();
            let snap = bot.player_snapshot();

            if !snap.logged_in {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            self.sync_cell_state(&snap.cell, &snap.map);

            let Some(flash) = bot.flash() else {
                std::thread::sleep(Duration::from_millis(300));
                continue;
            };

            // Wait while map is loading
            if flash.call_bool("isMapLoading", &[]).unwrap_or(false) {
                std::thread::sleep(Duration::from_millis(300));
                continue;
            }

            let ultra = cfg.ultra_boss_mode();
            if !initial_enrage_checked && ultra.uses_enrage() {
                initial_enrage_checked = true;
                ensure_potion_equipped(&flash, "Scroll of Enrage");
            }

            // 1. Follow target player (map + cell chase, matching `MaidRemake.cs`)
            let target_player = cfg.target.trim().to_string();
            let my_name = snap.username.trim().to_string();
            if !target_player.is_empty()
                && !target_player.eq_ignore_ascii_case(&my_name)
                && !self.is_unfollow()
                && !self.is_on_pause()
                && last_follow_check.elapsed() >= Duration::from_millis(1500)
            {
                last_follow_check = Instant::now();
                let in_map = is_player_in_map(&flash, &target_player);
                if !in_map {
                    let fails = self.goto_fail_count.fetch_add(1, Ordering::AcqRel) + 1;
                    let limit = cfg.stop_failed_goto_limit.max(1);
                    if cfg.stop_failed_goto && fails >= limit {
                        bot.logs.push_debug(format!(
                            "[Maid] Stopping: failed to goto `{target_player}` {fails}/{limit} times"
                        ));
                        self.stop(&bot);
                        break;
                    }
                    // Match `MaidRemake.cs::gotoTarget`: only exit combat if currently in combat
                    if snap.state == 2 {
                        let _ = flash.call_bool("cancelTarget", &[]);
                        if !snap.cell.is_empty() {
                            let pad = if snap.pad.is_empty() {
                                "Spawn"
                            } else {
                                snap.pad.as_str()
                            };
                            let _ = flash.call_str(
                                "moveToCell",
                                &[FlashArg::from(snap.cell.as_str()), FlashArg::from(pad)],
                            );
                            std::thread::sleep(Duration::from_millis(250));
                        }
                    }
                    let pkt = format!("%xt%zm%cmd%1%goto%{target_player}%");
                    let _ = bot.capture.send_to_server(&pkt);
                    std::thread::sleep(Duration::from_millis(600));
                    continue;
                } else {
                    self.goto_fail_count.store(0, Ordering::Release);
                    // Match `MaidRemake.cs::chaseTargetCell`: if master is in the same room but a
                    // different cell (e.g. idle when Maid started), jump to master's cell once.
                    if !is_player_in_my_cell(&flash, &target_player)
                        && let Some((t_cell, t_pad)) = get_target_cell_pad(&flash, &target_player)
                            && !t_cell.eq_ignore_ascii_case(&snap.cell)
                        {
                            if snap.state == 2 {
                                let _ = flash.call_bool("cancelTarget", &[]);
                            }
                            let _ = flash.call_str(
                                "moveToCell",
                                &[FlashArg::from(t_cell.as_str()), FlashArg::from(t_pad.as_str())],
                            );
                            let _ = flash.call_bool("setSpawnPoint", &[]);
                            std::thread::sleep(Duration::from_millis(800));
                            continue;
                        }
                }
            }

            // 2. Equip Scroll of Enrage for Ultra Boss taunt modes (every 5s)
            if ultra.uses_enrage() && last_enrage_check.elapsed() >= Duration::from_secs(5) {
                last_enrage_check = Instant::now();
                ensure_potion_equipped(&flash, "Scroll of Enrage");
            }

            // 3. Auto Potion mode (every 3s)
            if ultra == UltraBossMode::AutoPotion
                && last_potion_check.elapsed() >= Duration::from_secs(3)
            {
                last_potion_check = Instant::now();
                for &pot in AUTO_POTIONS {
                    if flash
                        .call_bool("hasItem", &[FlashArg::from(pot), FlashArg::from(1)])
                        .unwrap_or(false)
                    {
                        ensure_potion_equipped(&flash, pot);
                        if is_skill_ready(&flash, "5") {
                            let _ = flash.call_bool("useSkill", &[FlashArg::from("5")]);
                        }
                        break;
                    }
                }
            }

            // 4. Stop Attack mode (rest + optional buff skills)
            if self.is_stop_attack() {
                if flash.call_bool("hasTarget", &[]).unwrap_or(false) {
                    let _ = flash.call_bool("cancelTarget", &[]);
                }
                if cfg.buff_stop_attack {
                    for s in cfg.parsed_buff_skills() {
                        if !self.is_running() || !self.is_stop_attack() {
                            break;
                        }
                        if is_skill_ready(&flash, &s) {
                            let _ = flash.call_bool("useSkill", &[FlashArg::from(s.as_str())]);
                            std::thread::sleep(Duration::from_millis(cfg.skill_delay.max(100) as u64));
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }

            // 5. Force skill from Special Anims trigger (pause attack 700ms before, 250ms after)
            if self.force_skill.swap(false, Ordering::AcqRel) {
                let act = cfg.special_act.to_string();
                crate::commands::combat::force_use_skill_with_pause(&bot, &flash, &act, true);
                continue;
            }

            // 6. Safe Skill (Heal when HP% <= SafeSkillHP; disabled when UseSmartCombat is active)
            if cfg.safe_skill && !cfg.use_smart_combat && snap.max_hp > 0 {
                let hp_pct = (snap.hp.max(0).saturating_mul(100)) / snap.max_hp;
                if hp_pct <= cfg.safe_skill_hp as i32 {
                    for s in cfg.parsed_safe_skills() {
                        if !self.is_running() || self.is_stop_attack() {
                            break;
                        }
                        if is_skill_ready(&flash, &s) {
                            let _ = flash.call_bool("useSkill", &[FlashArg::from(s.as_str())]);
                            std::thread::sleep(Duration::from_millis(cfg.skill_delay.max(100) as u64));
                        }
                    }
                }
            }

            // 7. Target selection: LockTarget > Attack Priority > "*" (mirrors `MaidRemake.cs`)
            let has_target = flash.call_bool("hasTarget", &[]).unwrap_or(false);
            let locked = self.lock_target.read().clone();
            if let Some(ref lock_mon) = locked {
                let (cur_name, cur_id) = if has_target {
                    read_current_target(&flash)
                } else {
                    (None, None)
                };
                if !has_target || !target_matches_spec(cur_name.as_deref(), cur_id.as_deref(), lock_mon) {
                    attack_target_spec(&flash, lock_mon);
                }
            } else if cfg.attack_priority {
                let (cur_name, cur_id) = if has_target {
                    read_current_target(&flash)
                } else {
                    (None, None)
                };
                let mut targeted = false;
                for mon in cfg.parsed_attack_priority() {
                    if has_target && target_matches_spec(cur_name.as_deref(), cur_id.as_deref(), &mon)
                    {
                        targeted = true;
                        break;
                    }
                    if is_monster_available(&flash, &mon) {
                        attack_target_spec(&flash, &mon);
                        targeted = true;
                        break;
                    }
                }
                if !targeted && !has_target {
                    let _ = flash.call_bool("attackMonster", &[FlashArg::from("*")]);
                }
            } else if !has_target {
                let _ = flash.call_bool("attackMonster", &[FlashArg::from("*")]);
            }

            // Never spam offensive skills if no monster target is active
            if !flash.call_bool("hasTarget", &[]).unwrap_or(false) {
                std::thread::sleep(Duration::from_millis(cfg.skill_delay.max(80) as u64));
                continue;
            }

            // Ultra Gramiel auto-taunt once Grace Crystals are down
            if snap.map.eq_ignore_ascii_case("ultragramiel")
                && !is_monster_available(&flash, "Grace Crystal")
                && get_aura_value(&flash, false, "Focus") < 1.0
                && get_aura_value(&flash, true, "Vendetta") < 1.0
                && is_skill_ready(&flash, "5")
            {
                let _ = flash.call_bool("useSkill", &[FlashArg::from("5")]);
                std::thread::sleep(Duration::from_millis(cfg.skill_delay.max(80) as u64));
                continue;
            }

            // 8. Smart Combat override (bypasses Preset, Skills, Special Anims & Taunt Cycle)
            if cfg.use_smart_combat {
                crate::commands::combat::cast_smart_skill(
                    &flash,
                    &bot.smart_combat,
                    &bot.smart_combat_store,
                    crate::engine::world::counter_attack(&bot).is_some(),
                );
                std::thread::sleep(Duration::from_millis(cfg.skill_delay.max(80) as u64));
                continue;
            }

            // 9. Aura-aware SpecialCombo for presets (CSH, AI, AM, AP)
            if let Some(combo_skill) = self.pick_special_combo_skill(&flash, cfg.class_preset)
                && is_skill_ready(&flash, combo_skill) {
                    let _ = flash.call_bool("useSkill", &[FlashArg::from(combo_skill)]);
                    std::thread::sleep(Duration::from_millis(cfg.skill_delay.max(80) as u64));
                    continue;
                }

            // 9. Normal skill rotation
            let skills = cfg.parsed_skills();
            if !skills.is_empty() {
                let s = &skills[skill_idx % skills.len()];
                if cfg.wait_skill {
                    // Wait up to 2.5s for this skill to come off cooldown
                    let deadline = Instant::now() + Duration::from_millis(2500);
                    while self.is_running()
                        && !self.is_stop_attack()
                        && !self.force_skill.load(Ordering::Acquire)
                        && !is_skill_ready(&flash, s)
                        && Instant::now() < deadline
                    {
                        std::thread::sleep(Duration::from_millis(60));
                    }
                    if self.is_running() && !self.is_stop_attack() {
                        let _ = flash.call_bool("useSkill", &[FlashArg::from(s.as_str())]);
                        skill_idx = skill_idx.wrapping_add(1);
                    }
                } else {
                    if is_skill_ready(&flash, s) {
                        let _ = flash.call_bool("useSkill", &[FlashArg::from(s.as_str())]);
                    }
                    skill_idx = skill_idx.wrapping_add(1);
                }
            }

            std::thread::sleep(Duration::from_millis(cfg.skill_delay.max(80) as u64));
        }
    }

    /// Aura-aware SpecialCombo mirroring `MaidRemake.cs` (`CSH`, `CSHv2`, `AI`, `AM`, `AP`).
    fn pick_special_combo_skill(&self, flash: &Flash, preset: MaidPreset) -> Option<&'static str> {
        match preset {
            MaidPreset::AP => {
                // Keep Righteous Seal (skill 3) active when aura drops
                let aura = get_aura_value(flash, true, "Righteous Seal");
                if aura <= 0.0 && is_skill_ready(flash, "3") {
                    return Some("3");
                }
                None
            }
            MaidPreset::AM => {
                // Maintain Corporeal Ascension / Arcane Sigil
                let corporeal = get_aura_value(flash, true, "Corporeal Ascension");
                if corporeal <= 0.0 && is_skill_ready(flash, "4") {
                    return Some("4");
                }
                None
            }
            MaidPreset::AI => {
                // Arcana Invoker: fire skill 4 when The World is active
                let world = get_aura_value(flash, true, "The World");
                if world > 0.0 && is_skill_ready(flash, "4") {
                    return Some("4");
                }
                None
            }
            MaidPreset::CSH | MaidPreset::CSHv2 => {
                // Chrono ShadowHunter: reload (skill 1) when bullets are empty
                let rounds = get_aura_value(flash, true, "Rounds");
                if rounds <= 0.0 && is_skill_ready(flash, "1") {
                    return Some("1");
                }
                None
            }
            _ => None,
        }
    }
}

fn is_player_in_map(flash: &Flash, username: &str) -> bool {
    flash
        .call_str("playersInMap", &[])
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .map(|list| {
            list.iter()
                .any(|p| p.trim().eq_ignore_ascii_case(username.trim()))
        })
        .unwrap_or(false)
}

fn is_player_in_my_cell(flash: &Flash, username: &str) -> bool {
    flash
        .call_bool("getCellPlayers", &[FlashArg::from(username.trim())])
        .unwrap_or(true)
}

fn get_target_cell_pad(flash: &Flash, username: &str) -> Option<(String, String)> {
    #[derive(serde::Deserialize)]
    struct CellPad {
        cell: String,
        pad: String,
    }
    let cp = flash
        .call_json::<CellPad>("getPlayerCellPad", &[FlashArg::from(username.trim())])
        .ok()?;
    if cp.cell.trim().is_empty() {
        return None;
    }
    let pad = if cp.pad.trim().is_empty() {
        "Spawn".to_string()
    } else {
        cp.pad
    };
    Some((cp.cell, pad))
}

fn is_skill_ready(flash: &Flash, idx: &str) -> bool {
    flash
        .call_int("skillAvailable", &[FlashArg::from(idx)])
        .map(|v| v == 0)
        .unwrap_or(true)
}

fn get_aura_value(flash: &Flash, is_self: bool, aura_name: &str) -> f64 {
    flash
        .call_int("getAurasValue", &[FlashArg::Bool(is_self), FlashArg::from(aura_name)])
        .unwrap_or(0) as f64
}

fn ensure_potion_equipped(flash: &Flash, name: &str) {
    crate::commands::item::equip_potion_by_name(flash, name);
}

fn read_current_target(flash: &Flash) -> (Option<String>, Option<String>) {
    let Ok(obj) = flash.get::<serde_json::Value>("world.myAvatar.target.objData") else {
        return (None, None);
    };
    let name = obj
        .get("strMonName")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_lowercase);
    let extract_id = |v: &serde_json::Value| -> Option<String> {
        v.as_str()
            .map(ToString::to_string)
            .or_else(|| v.as_i64().map(|n| n.to_string()))
    };
    let mon_id = obj.get("MonMapID").and_then(extract_id).or_else(|| {
        flash
            .get::<serde_json::Value>("world.myAvatar.target.dataLeaf.MonMapID")
            .ok()
            .and_then(|v| extract_id(&v))
    });
    (name, mon_id)
}

fn target_matches_spec(cur_name: Option<&str>, cur_id: Option<&str>, spec: &str) -> bool {
    if let Some(id) = parse_mon_map_id(spec) {
        return cur_id == Some(id);
    }
    let needle = spec.trim().to_ascii_lowercase();
    !needle.is_empty() && cur_name.is_some_and(|n| n.contains(&needle))
}

fn parse_mon_map_id(spec: &str) -> Option<&str> {
    let trimmed = spec.trim();
    let lower_prefix = trimmed.get(..3)?;
    if matches!(
        lower_prefix.to_ascii_lowercase().as_str(),
        "id:" | "id." | "id'" | "id-"
    ) {
        let rest = trimmed[3..].trim();
        if !rest.is_empty() {
            return Some(rest);
        }
    }
    None
}

fn is_monster_available(flash: &Flash, spec: &str) -> bool {
    if let Some(id) = parse_mon_map_id(spec) {
        flash
            .call_bool("isMonsterAvailableByMonMapId", &[FlashArg::from(id)])
            .unwrap_or(false)
    } else {
        flash
            .call_bool("isMonsterAvailable", &[FlashArg::from(spec.trim())])
            .unwrap_or(false)
    }
}

fn attack_target_spec(flash: &Flash, spec: &str) {
    if let Some(id) = parse_mon_map_id(spec) {
        let _ = flash.call_bool("attackMonsterByMonMapId", &[FlashArg::from(id)]);
    } else {
        let _ = flash.call_bool("attackMonster", &[FlashArg::from(spec.trim())]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::maid::config::{parse_locked_map_entries, parse_whitelist_entries};

    #[test]
    fn maid_config_roundtrip_grimlite_li_json() {
        let li_json = r#"{
            "Target": "LeaderPlayer",
            "SkillList": "1,2,3,4",
            "LockedZoneHandlerMaps": "whitemap-100000;Enter;Spawn\nyulgar-9999;Enter;Spawn",
            "SafeSkillList": "2,3",
            "BuffStopAttackList": "5",
            "AttackPriorityMonster": "id.2,Ultra Gramiel",
            "SpecialMsg": "tc;2;Ultra Gramiel;0;1",
            "WhitelistMapMaps": "ultraengineer;r2\nyulgar",
            "RelogDelay": 4500,
            "SkillDelay": 150,
            "SafeSkillHP": 65,
            "SpecialAct": 5,
            "UltraBossExtra": 7,
            "AntiCounter": true,
            "CopyWalk": true,
            "AttackPriority": true,
            "BuffStopAttack": true,
            "WaitSkill": true,
            "StopFailedGoto": true,
            "LockedZoneHandler": true,
            "WhitelistMap": true,
            "GlobalHotkey": true,
            "SafeSkill": true
        }"#;

        let cfg = MaidConfig::from_json(li_json).expect("should parse Grimlite-Li MaidConfig");
        assert_eq!(cfg.target, "LeaderPlayer");
        assert!(cfg.special_anims);
        assert_eq!(cfg.stop_failed_goto_limit, 5);
        assert_eq!(cfg.ultra_boss_mode(), UltraBossMode::GramielL1);
        assert_eq!(UltraBossMode::AutoPotion.as_index(), 11);
        assert!(cfg.ultra_boss_mode().uses_enrage());
        assert_eq!(cfg.parsed_attack_priority(), vec!["id.2", "Ultra Gramiel"]);

        let locked = parse_locked_map_entries(&cfg.locked_zone_handler_maps);
        assert_eq!(locked.len(), 2);
        assert_eq!(locked[0].map, "whitemap-100000");
        assert_eq!(locked[1].cell, "Enter");

        let wl = parse_whitelist_entries(&cfg.whitelist_map_maps);
        assert_eq!(wl.len(), 2);
        assert_eq!(wl[0].map, "ultraengineer");
        assert_eq!(wl[0].cell, "r2");
        assert_eq!(wl[1].map, "yulgar");
        assert_eq!(wl[1].cell, "all");
    }

    #[test]
    fn preset_applies_exact_settings() {
        let mut cfg = MaidConfig::default();
        MaidPreset::CSH.apply_to(&mut cfg);
        assert_eq!(cfg.skill_list, "3,2,3,3,0,3,3,4,1");
        assert_eq!(cfg.safe_skill_hp, 80);
        assert_eq!(cfg.buff_stop_attack_list, "5");
        assert!(cfg.wait_skill);
        assert!(!cfg.safe_skill);
        assert!(cfg.buff_stop_attack);
    }

    #[test]
    fn ultra_boss_p1_p2_alternates_odd_even_and_resets() {
        let maid = MaidEngine::default();
        let msg = "the sun converges!";

        // P1 = Odd (1st, 3rd...)
        assert!(maid.should_trigger_ultra_boss(UltraBossMode::AscSolsticeP1, msg, 0));
        assert!(!maid.should_trigger_ultra_boss(UltraBossMode::AscSolsticeP1, msg, 0));
        assert!(maid.should_trigger_ultra_boss(UltraBossMode::AscSolsticeP1, msg, 0));

        // Reset restores P1 to 1st (Odd) and P2 to 2nd (Even)
        maid.reset_specials();
        assert!(!maid.should_trigger_ultra_boss(UltraBossMode::AscSolsticeP2, msg, 0));
        assert!(maid.should_trigger_ultra_boss(UltraBossMode::AscSolsticeP2, msg, 0));
        assert!(!maid.should_trigger_ultra_boss(UltraBossMode::AscSolsticeP2, msg, 0));

        // Moving to another cell resets the counter automatically
        maid.reset_specials();
        maid.sync_cell_state("Boss", "solsticemoon");
        assert!(maid.should_trigger_ultra_boss(UltraBossMode::AscSolsticeP1, msg, 0));
        assert!(!maid.should_trigger_ultra_boss(UltraBossMode::AscSolsticeP1, msg, 0));
        maid.sync_cell_state("Enter", "solsticemoon");
        assert!(maid.should_trigger_ultra_boss(UltraBossMode::AscSolsticeP1, msg, 0));

        // Gramiel L1/L2 only count Left Crystal (mon_id == 2); R1/R2 only count Right Crystal (mon_id == 3)
        maid.reset_specials();
        let shatter = "defense shattering";
        assert!(!maid.should_trigger_ultra_boss(UltraBossMode::GramielL1, shatter, 3));
        assert!(maid.should_trigger_ultra_boss(UltraBossMode::GramielL1, shatter, 2));
        assert!(!maid.should_trigger_ultra_boss(UltraBossMode::GramielL1, shatter, 2));
        maid.reset_specials();
        assert!(!maid.should_trigger_ultra_boss(UltraBossMode::GramielR2, shatter, 2));
        assert!(!maid.should_trigger_ultra_boss(UltraBossMode::GramielR2, shatter, 3));
        assert!(maid.should_trigger_ultra_boss(UltraBossMode::GramielR2, shatter, 3));
    }

    #[test]
    fn special_anim_suffix_1_odd_and_2_even() {
        let cfg = MaidConfig {
            special_msg: "gathers|1, sun converges|2, shattering".to_string(),
            ..Default::default()
        };
        let triggers = cfg.parsed_special_triggers();
        assert_eq!(triggers.len(), 3);
        assert_eq!(triggers[0].text, "gathers");
        assert_eq!(triggers[0].parity, TriggerParity::Odd);
        assert_eq!(triggers[1].text, "sun converges");
        assert_eq!(triggers[1].parity, TriggerParity::Even);
        assert_eq!(triggers[2].text, "shattering");
        assert_eq!(triggers[2].parity, TriggerParity::Any);

        let maid = MaidEngine::default();
        // `|1` -> Odd (1st, 3rd)
        assert!(maid.should_trigger_special_anim(UltraBossMode::None, &triggers[0], "boss gathers.", 0));
        assert!(!maid.should_trigger_special_anim(UltraBossMode::None, &triggers[0], "boss gathers.", 0));
        assert!(maid.should_trigger_special_anim(UltraBossMode::None, &triggers[0], "boss gathers.", 0));
        // `|2` -> Even (2nd, 4th)
        assert!(!maid.should_trigger_special_anim(UltraBossMode::None, &triggers[1], "sun converges", 0));
        assert!(maid.should_trigger_special_anim(UltraBossMode::None, &triggers[1], "sun converges", 0));
        // Reset clears all pattern counts
        maid.reset_specials();
        assert!(!maid.should_trigger_special_anim(UltraBossMode::None, &triggers[1], "sun converges", 0));
        assert!(maid.should_trigger_special_anim(UltraBossMode::None, &triggers[0], "boss gathers.", 0));
    }
}
