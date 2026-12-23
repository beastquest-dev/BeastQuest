//! Readable progress for the running script or quest chain: the named phase, what the step is
//! doing, its time limit, and on failure what was tried and the likely cause.

use crate::theme;
use egui::{Color32, RichText, Ui};
use grimlite_bot::Bot;
use grimlite_bot::progress::{Phase, ProgressSnapshot};

/// What the running bot or quest chain is doing now, in one line.
pub fn step_line(bot: &Bot) -> String {
    let s = bot.progress.snapshot();
    let index = bot.runner.current_index();
    let (total, command) = bot.runner.with_config(|cfg| {
        let command = cfg.commands.get(index).map(|cmd| match cmd {
            grimlite_bot::gbot::BotCommand::Packet { .. } => "Sending a game message".to_owned(),
            grimlite_bot::gbot::BotCommand::Delay { ms } => format!("Waiting {ms} ms"),
            other => grimlite_bot::script_library::risk::plain_step(other),
        });
        (cfg.commands.len(), command)
    });
    let step = if total > 0 && index < total {
        format!("Step {} of {total}  ·  ", index + 1)
    } else {
        String::new()
    };
    let activity = if bot.runner.is_paused() { "Paused" }
        else if s.running && s.step == index + 1 && !s.detail.is_empty() { &s.detail }
        else { command.as_deref().unwrap_or("Starting...") };
    format!("{step}{activity}")
}

fn phase_color(phase: Phase) -> Color32 {
    match phase {
        Phase::Failed => theme::Palette::DANGER,
        Phase::Respawning => theme::Palette::WARNING,
        Phase::Finished => theme::Palette::SUCCESS,
        Phase::Idle | Phase::Stopped => theme::Palette::TEXT_MUTED,
        _ => theme::Palette::ACCENT_BRAND,
    }
}

/// Whether there is anything worth showing: a run in progress, or how the last one ended.
pub fn worth_showing(s: &ProgressSnapshot) -> bool {
    s.running || (!s.script.is_empty() && s.phase != Phase::Idle)
}

/// The hover text: everything the snapshot says, in plain words.
pub fn hover_text(s: &ProgressSnapshot) -> String {
    let mut out = vec![format!("{}: {}", s.script, s.phase_label)];
    if !s.detail.is_empty() {
        out.push(s.detail.clone());
    }
    if s.steps > 0 && s.step > 0 {
        out.push(format!("Step {} of {}", s.step, s.steps));
    }
    if let Some(t) = s.timeout_secs {
        out.push(format!("Gives up on this phase after {t} seconds with no progress"));
    }
    if s.deaths > 0 {
        out.push(format!("Died {} time{}", s.deaths, if s.deaths == 1 { "" } else { "s" }));
    }
    if let Some(w) = &s.warning {
        out.push(format!("Warning: {w}"));
    }
    if let Some(f) = &s.failure {
        out.push(format!("Stopped: {f}"));
    }
    out.join("\n")
}

/// One short line for the top bar, next to the Run Bot pill.
pub fn compact(ui: &mut Ui, bot: &Bot) {
    let s = bot.progress.snapshot();
    if !worth_showing(&s) {
        return;
    }
    let text = if s.phase == Phase::Failed {
        "stopped: see why".to_string()
    } else {
        s.phase_label.clone()
    };
    let short: String = if text.chars().count() > 38 {
        format!("{}...", text.chars().take(36).collect::<String>())
    } else {
        text
    };
    ui.label(RichText::new(short).small().color(phase_color(s.phase)))
        .on_hover_text(hover_text(&s));
}

/// The phase, its limit and any warning, under the Farm window's run bar.
pub fn panel(ui: &mut Ui, bot: &Bot) {
    let s = bot.progress.snapshot();
    if !worth_showing(&s) {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.0, phase_color(s.phase));
        ui.label(RichText::new(&s.phase_label).strong().color(phase_color(s.phase)));
        if s.steps > 0 && s.step > 0 {
            ui.label(
                RichText::new(format!("step {} of {}", s.step, s.steps))
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
            );
        }
        if let Some(t) = s.timeout_secs.filter(|_| s.running) {
            ui.label(
                RichText::new(format!("limit {t} s"))
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
            )
            .on_hover_text("This phase stops a quest chain when nothing moves for this long");
        }
    });
    if !s.detail.is_empty() {
        ui.label(RichText::new(&s.detail).small());
    }
    if let Some(w) = &s.warning {
        ui.label(RichText::new(w).small().color(theme::Palette::WARNING));
    }
    if let Some(f) = &s.failure {
        egui::Frame::new()
            .fill(theme::Palette::DANGER_BG)
            .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::DANGER_BORDER))
            .corner_radius(crate::theme::Radius::SMALL)
            .inner_margin(crate::theme::Pad::ROW)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(f).small().color(theme::Palette::DANGER));
            });
    }
}
