//! BeastQuest: the Advanced section at the end of the Performance window (Options >
//! Performance): the graphics adapter, the render and present threads, worker threads and
//! anti-aliasing, saved through `PerfAction::SetHardware` and used from the next start. "Auto"
//! picks for this computer (`auto_pick`) and says what it chose; a saved change offers Restart.

use crate::perf::{
    AntiAliasing, GpuInfo, GpuKind, HardwareSettings, HardwareView, PerfAction, PerfBridge,
    RestartBusy, Toggle,
};
use crate::theme;
use egui::{Id, RichText, Ui};

/// At least this many cores, with a graphics card, turns MSAA on.
pub const STRONG_CORES: usize = 6;
/// And at least this much memory (MB); 0 (unknown) does not hold it back.
pub const STRONG_MEMORY_MB: u64 = 8 * 1024;

/// Fixed worker thread counts offered besides "One per core" (only those up to the core count).
const WORKER_CHOICES: [u32; 7] = [1, 2, 4, 6, 8, 12, 16];

/// The label column's width; the controls take the rest.
const LABEL_W: f32 = 120.0;

/// What a dropdown takes besides its text: the 1 px margin, side padding and the arrow
/// (`theme::dropdown_with_height`), with a little to spare.
const COMBO_CHROME_W: f32 = 32.0;
/// What the open list takes besides an item's text: its frame and the item's padding.
const LIST_CHROME_W: f32 = 24.0;

/// What `auto_pick` decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoPick {
    pub settings: HardwareSettings,
    /// One sentence on what it chose and why, shown under the button.
    pub said: String,
}

/// The kind that decides for this computer: a graphics card if there is one, then built-in
/// graphics, then the rest, software last.
pub fn best_kind(gpus: &[GpuInfo]) -> GpuKind {
    let rank = |kind: GpuKind| match kind {
        GpuKind::Discrete => 0,
        GpuKind::Integrated => 1,
        GpuKind::Virtual => 2,
        GpuKind::Other => 3,
        GpuKind::Software => 4,
    };
    gpus.iter()
        .map(|gpu| gpu.kind)
        .min_by_key(|kind| rank(*kind))
        .unwrap_or(GpuKind::Other)
}

/// The Auto choice for a computer with this adapter kind, core count and memory (MB, 0 when
/// unknown). A graphics card with `STRONG_CORES` cores and `STRONG_MEMORY_MB` turns MSAA on;
/// anything else keeps the defaults (what BeastQuest did before these settings). The render and
/// present threads stay on Auto either way: on Windows that already turns them on (the render
/// thread with Smooth to screen, where it pays), and elsewhere neither has been run, so only
/// the player turns them on there. The adapter itself stays Auto here; `auto_for` names the card.
pub fn auto_pick(kind: GpuKind, cores: usize, memory_mb: u64) -> AutoPick {
    let enough_memory = memory_mb == 0 || memory_mb >= STRONG_MEMORY_MB;
    if kind == GpuKind::Discrete && cores >= STRONG_CORES && enough_memory {
        return AutoPick {
            settings: HardwareSettings {
                anti_aliasing: AntiAliasing::Msaa,
                ..HardwareSettings::default()
            },
            said: format!("Graphics card and {cores} cores: MSAA edges, threads on Auto."),
        };
    }
    let why = match kind {
        GpuKind::Discrete if cores < STRONG_CORES => {
            format!("Graphics card but {cores} cores (fewer than {STRONG_CORES})")
        }
        GpuKind::Discrete => format!("Graphics card but {} of memory", memory_text(memory_mb)),
        GpuKind::Integrated => "Built-in graphics".to_owned(),
        GpuKind::Software => "Software drawing".to_owned(),
        GpuKind::Virtual => "Virtual graphics".to_owned(),
        GpuKind::Other => "Unknown graphics".to_owned(),
    };
    AutoPick {
        settings: HardwareSettings::default(),
        said: format!("{why}: kept the defaults (Auto threads, Flash-style edges)."),
    }
}

/// `auto_pick` for this computer, naming the graphics card it relies on so a laptop that
/// would start on its built-in graphics uses the card.
pub fn auto_for(hardware: &HardwareView) -> AutoPick {
    let kind = best_kind(&hardware.gpus);
    let mut pick = auto_pick(kind, hardware.cores, hardware.total_memory_mb);
    if pick.settings.anti_aliasing == AntiAliasing::Msaa {
        pick.settings.gpu = hardware
            .gpus
            .iter()
            .find(|gpu| gpu.kind == GpuKind::Discrete)
            .map(|gpu| gpu.name.clone());
    }
    pick
}

fn memory_text(mb: u64) -> String {
    if mb % 1024 == 0 {
        format!("{} GB", mb / 1024)
    } else {
        format!("{mb} MB")
    }
}

/// The anti-aliasing choice as the panel shows it.
pub fn anti_aliasing_label(aa: AntiAliasing) -> &'static str {
    match aa {
        AntiAliasing::FlashStyle => "Flash-style",
        AntiAliasing::Msaa => "MSAA (4x at High quality)",
        AntiAliasing::Analytic => "Analytic (CPU renderer)",
    }
}

fn gpu_label(gpu: &GpuInfo) -> String {
    format!("{} ({})", gpu.name, gpu.kind.label())
}

fn workers_label(count: u32, cores: usize) -> String {
    if count == 0 {
        format!("One per core ({cores})")
    } else {
        count.to_string()
    }
}

/// The confirmation text for a restart that interrupts `busy`, or `None` when nothing would
/// be lost and the restart goes ahead at once.
pub fn restart_question(busy: RestartBusy) -> Option<String> {
    let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
    let mut parts = Vec::new();
    if busy.logged_in_tabs > 0 {
        parts.push(plural(busy.logged_in_tabs, "tab is logged in", "tabs are logged in"));
    }
    if busy.running_bots > 0 {
        parts.push(plural(busy.running_bots, "bot is running", "bots are running"));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "{}. BeastQuest closes and starts again with the new settings: every tab logs out and every bot stops.",
        parts.join(" and ")
    ))
}

/// Per-window state kept in egui's memory (the section is drawn by a free function).
#[derive(Clone, Default)]
struct Memory {
    /// What the last Auto press chose.
    said: Option<String>,
    /// The restart confirmation is up.
    confirming: bool,
}

fn memory_id() -> Id {
    Id::new("beastquest_perf_advanced_memory")
}

/// The section's contents, shown while it is open.
pub fn show(ui: &mut Ui, bridge: &PerfBridge) {
    let view = bridge.view();
    let hardware = &view.hardware;
    let mut memory: Memory = ui.ctx().data(|d| d.get_temp(memory_id())).unwrap_or_default();
    let saved = hardware.saved.clone();
    let mut picked = saved.clone();
    ui.spacing_mut().item_spacing.y = theme::Space::SM;
    let control_w = (ui.available_width() - LABEL_W - theme::Space::GRID.x).clamp(140.0, 320.0);

    // Graphics on its own full-width row: adapter names are long, and the window opens at
    // 380 px. A name that still does not fit ends in "..." and shows whole on hover.
    label(ui, "Graphics", "The graphics adapter BeastQuest draws with. Auto lets the system pick.");
    let gpu_w = ui.available_width().min(520.0);
    let text_w = gpu_w - COMBO_CHROME_W;
    let (current, name) = match &picked.gpu {
        None => ("Auto".to_owned(), "Auto".to_owned()),
        Some(name) => (
            hardware
                .gpus
                .iter()
                .find(|gpu| &gpu.name == name)
                .map_or_else(|| format!("{name} (not found, Auto)"), gpu_label),
            name.clone(),
        ),
    };
    let (shown, cut) = fit_gpu(ui, &current, &name, text_w);
    let combo = theme::dropdown(ui, "beastquest_perf_gpu", shown, gpu_w, |ui| {
        ui.selectable_value(&mut picked.gpu, None, "Auto");
        for gpu in &hardware.gpus {
            let full = gpu_label(gpu);
            let (item, cut) = fit_gpu(ui, &full, &gpu.name, text_w - LIST_CHROME_W);
            let item = ui.selectable_value(&mut picked.gpu, Some(gpu.name.clone()), item);
            if cut {
                item.on_hover_text(full);
            }
        }
    });
    if cut {
        combo.response.on_hover_text(current);
    }

    egui::Grid::new("beastquest_perf_advanced")
        .num_columns(2)
        .min_col_width(LABEL_W)
        .spacing(theme::Space::GRID)
        .show(ui, |ui| {
            label(ui, "Render thread", "Records each picture on its own thread. Auto: on with Smooth to screen on Windows. Needs the present thread: On brings it along, and Present thread Off keeps this off.");
            toggle(ui, "beastquest_perf_render_thread", &mut picked.render_thread, control_w);
            ui.end_row();

            label(ui, "Present thread", "Shows each frame from its own thread. Auto: on on Windows. Off also keeps the render thread off.");
            toggle(ui, "beastquest_perf_present_thread", &mut picked.present_thread, control_w);
            ui.end_row();

            label(ui, "Worker threads", "Threads for loading and decoding. One per core unless you pick a number.");
            let cores = hardware.cores.max(1);
            theme::dropdown(
                ui,
                "beastquest_perf_workers",
                workers_label(picked.worker_threads, cores),
                control_w,
                |ui| {
                    ui.selectable_value(&mut picked.worker_threads, 0, workers_label(0, cores));
                    let mut choices: Vec<u32> = WORKER_CHOICES
                        .into_iter()
                        .filter(|n| *n as usize <= cores)
                        .collect();
                    if saved.worker_threads != 0 && !choices.contains(&saved.worker_threads) {
                        choices.push(saved.worker_threads);
                        choices.sort_unstable();
                    }
                    for n in choices {
                        ui.selectable_value(&mut picked.worker_threads, n, n.to_string());
                    }
                },
            );
            ui.end_row();

            label(ui, "Anti-aliasing", "How shape edges are smoothed. MSAA is heavier and follows the game's Quality (Low 1x, Medium 2x, High 4x).");
            theme::dropdown(
                ui,
                "beastquest_perf_aa",
                anti_aliasing_label(picked.anti_aliasing),
                control_w,
                |ui| {
                    for aa in AntiAliasing::ALL {
                        ui.selectable_value(&mut picked.anti_aliasing, aa, anti_aliasing_label(aa));
                    }
                },
            );
            ui.end_row();
        });

    ui.horizontal_wrapped(|ui| {
        if theme::secondary_button(ui, "Auto", [72.0, theme::Space::CONTROL_H])
            .on_hover_text("Pick for this computer and say what was picked.")
            .clicked()
        {
            let pick = auto_for(hardware);
            picked = pick.settings;
            memory.said = Some(pick.said);
        }
        if let Some(said) = &memory.said {
            ui.label(RichText::new(said).small().color(theme::Palette::TEXT_MUTED));
        }
    });

    link_threads(&mut picked, &saved);
    if picked != saved {
        bridge.request(PerfAction::SetHardware(picked));
    }

    ui.label(RichText::new(hardware.in_use_text()).small().color(theme::Palette::TEXT_MUTED));
    for line in hardware.not_as_picked() {
        ui.label(RichText::new(line).small().color(theme::Palette::WARNING));
    }

    // Read again: a pick above is already in the view.
    let view = bridge.view();
    if view.hardware.needs_restart() {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Takes effect when BeastQuest next starts.")
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
            );
            if theme::secondary_button(ui, "Restart now", [110.0, theme::Space::CONTROL_H]).clicked() {
                if restart_question(view.busy).is_some() {
                    memory.confirming = true;
                } else {
                    bridge.request(PerfAction::RestartApp);
                }
            }
        });
    }
    ui.ctx().data_mut(|d| d.insert_temp(memory_id(), memory));
}

/// The restart confirmation, once asked for, drawn by the Performance window every frame
/// whether or not Advanced is open (so collapsing it neither hides nor keeps a question for
/// later). It stays up until answered: tabs that log out meanwhile change its text, never
/// take the restart the player asked for away. `window_open` false (the window closed)
/// drops it.
pub fn confirm(ctx: &egui::Context, bridge: &PerfBridge, window_open: bool) {
    let mut memory: Memory = ctx.data(|d| d.get_temp(memory_id())).unwrap_or_default();
    if !memory.confirming {
        return;
    }
    if !window_open || !bridge.view().hardware.needs_restart() {
        memory.confirming = false;
    } else {
        let question = restart_question(bridge.view().busy).unwrap_or_else(|| NOTHING_BUSY.to_owned());
        match theme::confirm_dialog(ctx, "beastquest_restart_app", "Restart BeastQuest?", &question, "Restart", true) {
            theme::ConfirmAction::Confirmed => {
                bridge.request(PerfAction::RestartApp);
                memory.confirming = false;
            }
            theme::ConfirmAction::Cancelled => memory.confirming = false,
            theme::ConfirmAction::Pending => {}
        }
    }
    ctx.data_mut(|d| d.insert_temp(memory_id(), memory));
}

/// The question once nothing is logged in or running any more (see `confirm`).
const NOTHING_BUSY: &str = "Nothing is logged in or running now. BeastQuest closes and starts again with the new settings.";

/// The render thread needs the present thread (see the app's `drawing_variables_with`): a
/// render thread just turned On brings a present thread that was Off back to Auto, and a
/// present thread just turned Off turns a render thread that was On off.
fn link_threads(picked: &mut HardwareSettings, saved: &HardwareSettings) {
    if picked == saved || picked.render_thread != Toggle::On || picked.present_thread != Toggle::Off {
        return;
    }
    if picked.render_thread != saved.render_thread {
        picked.present_thread = Toggle::Auto;
    } else {
        picked.render_thread = Toggle::Off;
    }
}

/// An adapter's label for `max_w`: whole, else its name without the kind, else the name cut
/// short; and whether anything was left out (the full label then goes on hover).
fn fit_gpu(ui: &Ui, label: &str, name: &str, max_w: f32) -> (String, bool) {
    let (whole, cut) = elide(ui, label, max_w);
    if !cut {
        return (whole, false);
    }
    (elide(ui, name, max_w).0, true)
}

/// `text` cut to fit `max_w` in button text, ending in "..." when cut (egui's own truncation
/// would cut it silently), and whether it was cut.
fn elide(ui: &Ui, text: &str, max_w: f32) -> (String, bool) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let width = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_owned(), font.clone(), theme::Palette::TEXT_PRIMARY)
            .size()
            .x
    };
    if width(text) <= max_w {
        return (text.to_owned(), false);
    }
    let chars: Vec<char> = text.chars().collect();
    // The longest prefix that fits with "..." after it.
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>().trim_end().to_owned() + "...";
        if width(&candidate) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    (chars[..lo].iter().collect::<String>().trim_end().to_owned() + "...", true)
}

fn label(ui: &mut Ui, text: &str, hint: &str) {
    ui.label(RichText::new(text).color(theme::Palette::TEXT_PRIMARY))
        .on_hover_text(hint);
}

fn toggle(ui: &mut Ui, id: &str, value: &mut Toggle, width: f32) {
    theme::dropdown(ui, id, value.label(), width, |ui| {
        for choice in Toggle::ALL {
            ui.selectable_value(value, choice, choice.label());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perf::{HardwareInUse, PerfView};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::sync::Arc;

    fn gpu(name: &str, kind: GpuKind) -> GpuInfo {
        GpuInfo { name: name.into(), kind, backend: "Vulkan".into() }
    }

    fn machine(gpus: Vec<GpuInfo>, cores: usize, memory_mb: u64) -> HardwareView {
        HardwareView {
            gpus,
            cores,
            total_memory_mb: memory_mb,
            in_use: HardwareInUse { gpu: "Auto".into(), worker_threads: cores, ..HardwareInUse::default() },
            ..HardwareView::default()
        }
    }

    #[test]
    fn auto_keeps_the_defaults_on_software_and_built_in_graphics() {
        for kind in [GpuKind::Software, GpuKind::Integrated, GpuKind::Virtual, GpuKind::Other] {
            for (cores, mb) in [(2, 4096), (16, 65_536), (8, 0)] {
                let pick = auto_pick(kind, cores, mb);
                assert_eq!(pick.settings, HardwareSettings::default(), "{kind:?} {cores} {mb}");
                assert!(pick.said.contains("kept the defaults"), "{}", pick.said);
            }
        }
        assert!(auto_pick(GpuKind::Software, 4, 8192).said.starts_with("Software drawing"));
        assert!(auto_pick(GpuKind::Integrated, 8, 16_384).said.starts_with("Built-in graphics"));
    }

    /// The threads stay on Auto: on Windows that turns them on already (the render thread
    /// where it pays, with Smooth to screen), and on Linux and macOS neither has been run, so
    /// Auto never turns them on there (review perf-ui#1 and app-core#0).
    #[test]
    fn auto_turns_msaa_on_for_a_graphics_card_with_six_cores_and_leaves_the_threads_on_auto() {
        let strong = auto_pick(GpuKind::Discrete, 6, 16_384);
        assert_eq!(strong.settings.render_thread, Toggle::Auto);
        assert_eq!(strong.settings.present_thread, Toggle::Auto);
        assert_eq!(strong.settings.anti_aliasing, AntiAliasing::Msaa);
        assert_eq!(strong.settings.worker_threads, 0);
        assert_eq!(strong.said, "Graphics card and 6 cores: MSAA edges, threads on Auto.");
        // Unknown memory does not hold it back; too few cores or too little memory does.
        assert_eq!(auto_pick(GpuKind::Discrete, 12, 0).settings.anti_aliasing, AntiAliasing::Msaa);
        let few = auto_pick(GpuKind::Discrete, 4, 32_768);
        assert_eq!(few.settings, HardwareSettings::default());
        assert!(few.said.starts_with("Graphics card but 4 cores"), "{}", few.said);
        let small = auto_pick(GpuKind::Discrete, 8, 4096);
        assert_eq!(small.settings, HardwareSettings::default());
        assert!(small.said.starts_with("Graphics card but 4 GB of memory"), "{}", small.said);
    }

    #[test]
    fn auto_names_the_card_on_a_computer_with_both_kinds() {
        let laptop = machine(
            vec![gpu("Intel UHD 630", GpuKind::Integrated), gpu("NVIDIA RTX 3060", GpuKind::Discrete)],
            8,
            16_384,
        );
        assert_eq!(best_kind(&laptop.gpus), GpuKind::Discrete);
        assert_eq!(auto_for(&laptop).settings.gpu.as_deref(), Some("NVIDIA RTX 3060"));
        let office = machine(vec![gpu("Intel UHD 630", GpuKind::Integrated)], 8, 16_384);
        assert_eq!(auto_for(&office).settings.gpu, None);
        assert_eq!(best_kind(&[]), GpuKind::Other);
        assert_eq!(best_kind(&[gpu("llvmpipe", GpuKind::Software), gpu("VM", GpuKind::Virtual)]), GpuKind::Virtual);
    }

    #[test]
    fn the_restart_question_counts_what_it_interrupts() {
        assert_eq!(restart_question(RestartBusy::default()), None);
        let one = restart_question(RestartBusy { logged_in_tabs: 1, running_bots: 0 }).unwrap();
        assert!(one.starts_with("1 tab is logged in. "), "{one}");
        let many = restart_question(RestartBusy { logged_in_tabs: 3, running_bots: 2 }).unwrap();
        assert!(many.starts_with("3 tabs are logged in and 2 bots are running. "), "{many}");
        let bots = restart_question(RestartBusy { logged_in_tabs: 0, running_bots: 1 }).unwrap();
        assert!(bots.starts_with("1 bot is running. "), "{bots}");
    }

    fn panel(view: PerfView, width: f32) -> Harness<'static, Arc<PerfBridge>> {
        let bridge = Arc::new(PerfBridge::new(view));
        let mut h = Harness::builder()
            .with_size(egui::vec2(width, 420.0))
            .build_ui_state(
                |ui, bridge: &mut Arc<PerfBridge>| {
                    theme::apply(ui.ctx());
                    show(ui, bridge);
                    confirm(ui.ctx(), bridge, true);
                },
                bridge,
            );
        h.run_steps(3);
        h
    }

    fn gaming_pc() -> PerfView {
        PerfView {
            hardware: machine(
                vec![
                    gpu("Intel(R) UHD Graphics 630", GpuKind::Integrated),
                    gpu("NVIDIA GeForce RTX 3060 Laptop GPU", GpuKind::Discrete),
                    gpu("llvmpipe (LLVM 17.0.6, 256 bits)", GpuKind::Software),
                ],
                12,
                32_768,
            ),
            ..PerfView::default()
        }
    }

    /// Opens the dropdown with `current` showing and picks `choice`.
    fn pick(h: &mut Harness<'static, Arc<PerfBridge>>, current: &str, choice: &str) {
        h.get_all_by_role(egui::accesskit::Role::ComboBox)
            .find(|node| node.value().as_deref() == Some(current) || node.accesskit_node().label().as_deref() == Some(current))
            .unwrap_or_else(|| panic!("no dropdown showing {current:?}"))
            .click();
        h.run_steps(2);
        h.get_by_label(choice).click();
        h.run_steps(2);
    }

    #[test]
    fn picking_a_value_sends_the_matching_hardware_action() {
        let mut h = panel(gaming_pc(), 520.0);
        let bridge = h.state().clone();
        assert!(bridge.take_actions().is_empty(), "drawing alone sent something");

        pick(&mut h, "Auto", "NVIDIA GeForce RTX 3060 Laptop GPU (Graphics card)");
        let expect = HardwareSettings { gpu: Some("NVIDIA GeForce RTX 3060 Laptop GPU".into()), ..HardwareSettings::default() };
        assert_eq!(bridge.take_actions(), vec![PerfAction::SetHardware(expect.clone())]);

        pick(&mut h, "Flash-style", "MSAA (4x at High quality)");
        let expect = HardwareSettings { anti_aliasing: AntiAliasing::Msaa, ..expect };
        assert_eq!(bridge.take_actions(), vec![PerfAction::SetHardware(expect.clone())]);

        pick(&mut h, "One per core (12)", "4");
        let expect = HardwareSettings { worker_threads: 4, ..expect };
        assert_eq!(bridge.take_actions(), vec![PerfAction::SetHardware(expect.clone())]);

        // Both thread rows show Auto; the first is the render thread.
        pick(&mut h, "Auto", "Off");
        let expect = HardwareSettings { render_thread: Toggle::Off, ..expect };
        assert_eq!(bridge.take_actions(), vec![PerfAction::SetHardware(expect)]);
        assert!(bridge.take_actions().is_empty(), "a pick was sent twice");
    }

    #[test]
    fn auto_picks_for_this_computer_and_says_what_it_chose() {
        let mut h = panel(gaming_pc(), 520.0);
        let bridge = h.state().clone();
        auto_button(&h).click();
        h.run_steps(2);
        h.get_by_label("Graphics card and 12 cores: MSAA edges, threads on Auto.");
        assert_eq!(bridge.take_actions(), vec![PerfAction::SetHardware(auto_for(&gaming_pc().hardware).settings)]);
        // Saved but not started with: Restart is offered.
        h.get_by_label("Takes effect when BeastQuest next starts.");
        h.get_by_label("Restart now");
    }

    fn auto_button<'a>(h: &'a Harness<'static, Arc<PerfBridge>>) -> egui_kittest::Node<'a> {
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Auto")
    }

    fn changed(busy: RestartBusy) -> PerfView {
        let mut view = gaming_pc();
        view.hardware.saved.anti_aliasing = AntiAliasing::Msaa;
        view.busy = busy;
        view
    }

    #[test]
    fn restart_with_nothing_running_goes_ahead_at_once() {
        let mut h = panel(changed(RestartBusy::default()), 520.0);
        let bridge = h.state().clone();
        h.get_by_label("Restart now").click();
        h.run_steps(2);
        assert_eq!(bridge.take_actions(), vec![PerfAction::RestartApp]);
        assert!(h.query_all_by_label("Restart BeastQuest?").count() == 0, "asked with nothing to lose");
    }

    #[test]
    fn restart_with_tabs_or_bots_asks_first_and_names_them() {
        let mut h = panel(changed(RestartBusy { logged_in_tabs: 2, running_bots: 1 }), 520.0);
        let bridge = h.state().clone();
        h.get_by_label("Restart now").click();
        h.run_steps(3);
        assert!(h.query_all_by_label("Restart BeastQuest?").count() > 0, "no confirmation");
        h.get_by_label_contains("2 tabs are logged in and 1 bot is running.");
        assert!(bridge.take_actions().is_empty(), "restarted before the answer");

        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert!(bridge.take_actions().is_empty(), "Cancel restarted");
        assert!(h.query_all_by_label("Restart BeastQuest?").count() == 0);

        h.get_by_label("Restart now").click();
        h.run_steps(3);
        h.get_by_label("Restart").click();
        h.run_steps(2);
        assert_eq!(bridge.take_actions(), vec![PerfAction::RestartApp]);
    }

    /// Tabs logging out while the question is up change its text; the restart the player
    /// asked for is not dropped (review perf-ui#4).
    #[test]
    fn the_restart_question_stays_up_when_the_tabs_log_out_meanwhile() {
        let mut h = panel(changed(RestartBusy { logged_in_tabs: 1, running_bots: 0 }), 520.0);
        let bridge = h.state().clone();
        h.get_by_label("Restart now").click();
        h.run_steps(3);
        h.get_by_label_contains("1 tab is logged in.");
        bridge.update_view(|view| view.busy = RestartBusy::default());
        h.run_steps(3);
        assert!(h.query_all_by_label("Restart BeastQuest?").count() > 0, "the question went away");
        h.get_by_label_contains("Nothing is logged in or running now.");
        assert!(bridge.take_actions().is_empty(), "restarted before the answer");
        h.get_by_label("Restart").click();
        h.run_steps(2);
        assert_eq!(bridge.take_actions(), vec![PerfAction::RestartApp]);
    }

    /// The real window: the question stays up when Advanced is collapsed, and closing the
    /// window drops it, so it never pops up later (review perf-ui#4).
    #[test]
    fn the_restart_question_follows_the_window_not_the_section() {
        let mut window = super::super::PerformanceWindow::default();
        window.set_bridge(Arc::new(PerfBridge::new(changed(RestartBusy { logged_in_tabs: 2, running_bots: 0 }))));
        window.open = true;
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280.0, 900.0))
            .build_ui_state(
                |ui, w: &mut super::super::PerformanceWindow| {
                    theme::apply(ui.ctx());
                    w.show(&ui.ctx().clone());
                },
                window,
            );
        h.run_steps(3);
        h.get_by_label("Advanced").click();
        h.run_steps(5);
        h.get_by_label("Restart now").click();
        h.run_steps(3);
        assert!(h.query_all_by_label("Restart BeastQuest?").count() > 0, "no confirmation");
        h.get_by_label("Advanced").click();
        h.run_steps(5);
        assert!(h.query_by_label("Graphics").is_none(), "Advanced did not collapse");
        assert!(h.query_all_by_label("Restart BeastQuest?").count() > 0, "collapsing hid the question");

        h.state_mut().open = false;
        h.run_steps(3);
        h.state_mut().open = true;
        h.run_steps(3);
        h.get_by_label("Advanced").click();
        h.run_steps(5);
        assert!(h.query_all_by_label("Restart BeastQuest?").count() == 0, "a closed window's question came back");
    }

    /// The render thread needs the present thread: the panel never saves one without the
    /// other (review perf-ui#0).
    #[test]
    fn the_render_thread_is_never_saved_without_the_present_thread() {
        let card = Some("NVIDIA GeForce RTX 3060 Laptop GPU".to_owned());
        // Present thread Off, render thread turned On: the present thread comes back to Auto.
        let mut view = gaming_pc();
        view.hardware.saved = HardwareSettings { gpu: card.clone(), present_thread: Toggle::Off, ..HardwareSettings::default() };
        view.hardware.started = view.hardware.saved.clone();
        let mut h = panel(view, 520.0);
        let bridge = h.state().clone();
        pick(&mut h, "Auto", "On");
        let expect = HardwareSettings { gpu: card.clone(), render_thread: Toggle::On, ..HardwareSettings::default() };
        assert_eq!(bridge.take_actions(), vec![PerfAction::SetHardware(expect)]);

        // Render thread On, present thread turned Off: the render thread goes off.
        let mut view = gaming_pc();
        view.hardware.saved = HardwareSettings { gpu: card.clone(), render_thread: Toggle::On, ..HardwareSettings::default() };
        view.hardware.started = view.hardware.saved.clone();
        let mut h = panel(view, 520.0);
        let bridge = h.state().clone();
        pick(&mut h, "Auto", "Off");
        let expect = HardwareSettings { gpu: card, render_thread: Toggle::Off, present_thread: Toggle::Off, ..HardwareSettings::default() };
        assert_eq!(bridge.take_actions(), vec![PerfAction::SetHardware(expect)]);
    }

    /// What this run really uses shows, and a picked card or thread it fell back from is
    /// said, not shown as if in use (review perf-ui#2).
    #[test]
    fn the_panel_says_what_this_run_really_uses() {
        let mut view = gaming_pc();
        view.hardware.started = HardwareSettings {
            gpu: Some("NVIDIA GeForce RTX 3060 Laptop GPU".into()),
            render_thread: Toggle::On,
            ..HardwareSettings::default()
        };
        view.hardware.saved = view.hardware.started.clone();
        view.hardware.in_use.gpu = "Intel(R) UHD Graphics 630".into();
        let h = panel(view, 520.0);
        h.get_by_label_contains("In use now: Intel(R) UHD Graphics 630; render thread off");
        h.get_by_label("NVIDIA GeForce RTX 3060 Laptop GPU was picked, but this run uses Intel(R) UHD Graphics 630.");
        h.get_by_label("Render thread On was picked, but it is off in this run.");
        // As picked: only the in-use line.
        let h = panel(gaming_pc(), 520.0);
        h.get_by_label_contains("In use now: Auto;");
        assert!(h.query_by_label_contains("was picked").is_none());
    }

    #[test]
    fn no_restart_is_offered_while_nothing_waits_for_one() {
        let h = panel(gaming_pc(), 520.0);
        assert!(h.query_by_label("Restart now").is_none());
        assert!(h.query_by_label("Takes effect when BeastQuest next starts.").is_none());
    }

    /// A long adapter name, as Mesa reports some.
    const LONGEST: &str =
        "Intel(R) Arc(TM) A770M Graphics (DG2) Mesa Intel(R) Xe Driver 24.0.9-0ubuntu0.2 (LLVM 17.0.6)";

    /// Every text drawn sits inside its clip and left of `width`, and none was cut short by
    /// egui (which elides it without saying so, `Galley::elided`).
    fn assert_fits(h: &Harness<'static, Arc<PerfBridge>>, width: f32, step: &str) {
        let mut texts = 0;
        for clipped in h.output().shapes.iter() {
            if let egui::Shape::Text(text) = &clipped.shape {
                texts += 1;
                let rect = text.visual_bounding_rect();
                let words = text.galley.text();
                assert!(clipped.clip_rect.contains_rect(rect), "{width} px, {step}: {words:?} at {rect:?} is cut off by {:?}", clipped.clip_rect);
                assert!(rect.right() <= width, "{width} px, {step}: {words:?} runs past the edge: {rect:?}");
                assert!(!text.galley.elided, "{width} px, {step}: {words:?} was cut short silently");
            }
        }
        assert!(texts >= 10, "{width} px, {step}: only {texts} texts drawn");
    }

    fn gpu_combo_text(h: &Harness<'static, Arc<PerfBridge>>) -> String {
        h.get_all_by_role(egui::accesskit::Role::ComboBox)
            .next()
            .and_then(|node| node.value())
            .expect("the Graphics dropdown")
    }

    /// At the window's 380 px and at 520 px, with the longest adapter picked, its list open,
    /// then Auto pressed and Restart offered: nothing is cut off. The long name ends in "..."
    /// and shows whole on hover; a usual laptop card name shows whole.
    #[test]
    fn the_section_fits_at_380_and_520_px_without_clipping() {
        for width in [380.0, 520.0] {
            let mut view = changed(RestartBusy::default());
            view.hardware.gpus.push(gpu(LONGEST, GpuKind::Integrated));
            view.hardware.saved.gpu = Some(LONGEST.into());
            let mut h = panel(view, width);
            assert_fits(&h, width, "longest picked");
            let full = format!("{LONGEST} (Built-in graphics)");
            let shown = gpu_combo_text(&h);
            assert!(shown.ends_with("...") && LONGEST.starts_with(shown.trim_end_matches("...")), "{width} px: {shown:?}");

            h.get_all_by_role(egui::accesskit::Role::ComboBox).next().unwrap().hover();
            h.run_steps(60);
            assert!(h.query_all_by_label(&full).count() > 0, "{width} px: no full name on hover");

            h.get_all_by_role(egui::accesskit::Role::ComboBox).next().unwrap().click();
            h.run_steps(3);
            assert_fits(&h, width, "list open");
            h.key_press(egui::Key::Escape);
            h.run_steps(3);

            auto_button(&h).click();
            h.run_steps(3);
            assert_fits(&h, width, "after Auto");
            // Whole at 520; at 380 without its kind (which hover shows), never cut short.
            let card = gpu_combo_text(&h);
            assert!(
                card == "NVIDIA GeForce RTX 3060 Laptop GPU (Graphics card)" || card == "NVIDIA GeForce RTX 3060 Laptop GPU",
                "{width} px: {card:?}"
            );
            if width >= 520.0 {
                assert!(card.ends_with("(Graphics card)"), "{card:?}");
            }
            h.get_by_label("Restart now");
        }
    }

    /// The real Performance window at the size it opens with (380 px wide before scaling),
    /// Advanced open and the longest adapter picked: no text in it is cut off sideways or cut
    /// short (text scrolled out of view above or below does not count).
    #[test]
    fn the_section_fits_in_the_performance_window_as_it_opens() {
        let mut view = changed(RestartBusy::default());
        view.hardware.gpus.push(gpu(LONGEST, GpuKind::Integrated));
        view.hardware.saved.gpu = Some(LONGEST.into());
        let mut window = super::super::PerformanceWindow::default();
        window.set_bridge(Arc::new(PerfBridge::new(view)));
        window.open = true;
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280.0, 900.0))
            .build_ui_state(
                |ui, w: &mut super::super::PerformanceWindow| {
                    theme::apply(ui.ctx());
                    w.show(&ui.ctx().clone());
                },
                window,
            );
        h.run_steps(3);
        h.get_by_label("Advanced").click();
        h.run_steps(5);
        assert!(h.query_all_by_label("Graphics").count() > 0, "Advanced did not open");
        let mut mine = 0;
        for clipped in h.output().shapes.iter() {
            if let egui::Shape::Text(text) = &clipped.shape {
                let rect = text.visual_bounding_rect();
                let clip = clipped.clip_rect;
                if !clip.y_range().intersects(rect.y_range()) {
                    continue;
                }
                let words = text.galley.text();
                if words.starts_with("Intel(R) Arc") {
                    mine += 1;
                }
                assert!(clip.x_range().contains(rect.min.x) && clip.x_range().contains(rect.max.x), "{words:?} at {rect:?} is cut off sideways by {clip:?}");
                assert!(!text.galley.elided, "{words:?} was cut short silently");
            }
        }
        assert!(mine > 0, "the Graphics dropdown is not in view");
    }
}
