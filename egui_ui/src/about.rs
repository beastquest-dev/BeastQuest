//! Detached About BeastQuest window: what the app is, the live AQW release, links, what's new,
//! a guide to the menus, and the notices the licences require.

use crate::{show_detached_window_sized, theme};
use egui::{CollapsingHeader, Context, RichText, ScrollArea};
use grimlite_bot::privacy::{self, GameRelease};
use std::sync::{Arc, Mutex};

const AQW_URL: &str = "https://www.aq.com";
const WIKI_URL: &str = "http://aqwwiki.wikidot.com";
/// The Grimlite Ri release this build started from.
const UPSTREAM_VERSION: &str = "0.7.1";

const WHATS_NEW: &[&str] = &[
    "AIO Beast: tick your goals, press Start, and it plays them in order.",
    "BeastQuest runs on Linux too.",
    "Farm > Bot Maker: type what you want and it makes the bot.",
    "Quest, item, drop and shop lists are built in.",
    "Joining another map in the middle of a fight works.",
    "Less work for your processor, idle and in busy towns.",
];

const MENU_GUIDE: &[(&str, &str)] = &[
    ("Accounts", "Save logins and sign in with one click. Shown until you log in."),
    ("Farm", "Pick a goal, then run a ready-made script or make your own."),
    ("Game Options", "Game tweaks such as walk speed and Lag Killer."),
    ("Tools", "Fast travel, shop and quest loader, gear picker and cosmetics."),
    ("Advanced", "Watch or send raw game messages, and load Lua plugins."),
    ("Settings", "Hotkeys, performance, the proxy and help."),
    ("Follower", "Follow another player and support them in fights."),
];

type ReleaseResult = Result<GameRelease, String>;

/// Detached About window.
#[derive(Default)]
pub struct AboutWindow {
    pub open: bool,
    release: Option<ReleaseResult>,
    release_slot: Arc<Mutex<Option<ReleaseResult>>>,
    release_requested: bool,
}

impl AboutWindow {
    /// Marks the live release as already asked for, so a test makes no network call.
    #[cfg(test)]
    pub(crate) fn skip_release_check(&mut self) {
        self.release_requested = true;
    }

    /// Asks the game server which release is live, once, the first time About opens.
    fn poll_release(&mut self, ctx: &Context) {
        if !self.release_requested {
            self.release_requested = true;
            let slot = self.release_slot.clone();
            std::thread::spawn(move || {
                let result = privacy::fetch_game_release();
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some(result);
                }
            });
        }
        if self.release.is_none() {
            if let Some(result) = self.release_slot.lock().ok().and_then(|mut g| g.take()) {
                self.release = Some(result);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(300));
            }
        }
    }

    pub fn show(&mut self, ctx: &Context, icon_tex: &egui::TextureHandle) {
        if !self.open {
            return;
        }
        self.poll_release(ctx);

        let mut open = self.open;
        show_detached_window_sized(
            ctx,
            "beastquest_about",
            "About BeastQuest",
            [430.0, 560.0],
            Some([340.0, 300.0]),
            &mut open,
            |ui| {
                ScrollArea::vertical()
                    .id_salt("beastquest_about_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width());
                        ui.add_space(crate::theme::Space::XS);
                        ui.horizontal(|ui| {
                            ui.image((icon_tex.id(), egui::vec2(48.0, 48.0)));
                            ui.add_space(crate::theme::Space::SM);
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("BeastQuest")
                                            .size(crate::theme::Type::HEADING)
                                            .strong()
                                            .color(theme::Palette::ACCENT_BRAND),
                                    );
                                    ui.label(
                                        RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                            .color(theme::Palette::TEXT_MUTED),
                                    );
                                });
                                ui.label(
                                    "A native Mac client for AdventureQuest Worlds. \
                                     No Flash needed.",
                                );
                            });
                        });
                        ui.add_space(crate::theme::Space::SM);
                        if ui
                            .button("Report a problem")
                            .on_hover_text(
                                "Make a short report to post on our Discord or GitHub. Asks before it collects anything",
                            )
                            .clicked()
                        {
                            crate::tools::report::request(ui.ctx());
                        }
                        ui.add_space(crate::theme::Space::SM);

                        theme::card(ui, "Scripts and bots", |ui| {
                            ui.label(
                                "Made by AQW community creators, and yours to run thanks to them. \
                                 The script list shows who wrote what, where the file says so.",
                            );
                        });
                        ui.add_space(crate::theme::Space::SM);

                        theme::card(ui, "Game", |ui| match &self.release {
                            None => {
                                ui.label(
                                    RichText::new("Checking the live release...")
                                        .color(theme::Palette::TEXT_MUTED),
                                );
                            }
                            Some(Ok(release)) => {
                                egui::Grid::new("beastquest_about_game")
                                    .num_columns(2)
                                    .spacing(crate::theme::Space::GRID)
                                    .show(ui, |ui| {
                                        ui.label(RichText::new("Release").weak());
                                        ui.label(RichText::new(&release.title).strong());
                                        ui.end_row();
                                        ui.label(RichText::new("Version").weak());
                                        ui.label(&release.version);
                                        ui.end_row();
                                        ui.label(RichText::new("Game file").weak());
                                        ui.label(&release.file);
                                        ui.end_row();
                                    });
                            }
                            Some(Err(e)) => {
                                ui.label(
                                    RichText::new(format!("Couldn't reach the game server: {e}"))
                                        .color(theme::Palette::DANGER),
                                );
                            }
                        });
                        ui.add_space(crate::theme::Space::SM);

                        theme::card(ui, "What's new", |ui| {
                            for line in WHATS_NEW {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("•").color(theme::Palette::ACCENT_BRAND),
                                    );
                                    ui.label(*line);
                                });
                            }
                        });
                        ui.add_space(crate::theme::Space::SM);

                        theme::card(ui, "Where things are", |ui| {
                            egui::Grid::new("beastquest_about_menus")
                                .num_columns(2)
                                .spacing(crate::theme::Space::GRID)
                                .show(ui, |ui| {
                                    for (menu, what) in MENU_GUIDE {
                                        ui.label(RichText::new(*menu).strong());
                                        ui.add(egui::Label::new(*what).wrap());
                                        ui.end_row();
                                    }
                                });
                            ui.add_space(crate::theme::Space::XXS);
                            ui.label(
                                RichText::new("Rest the pointer on any control for a hint.")
                                    .small()
                                    .color(theme::Palette::TEXT_MUTED),
                            );
                        });
                        ui.add_space(crate::theme::Space::SM);

                        theme::card(ui, "Links", |ui| {
                            egui::Grid::new("beastquest_about_links")
                                .num_columns(2)
                                .spacing(crate::theme::Space::GRID)
                                .show(ui, |ui| {
                                    ui.label(RichText::new("AQW").weak());
                                    ui.hyperlink_to("aq.com", AQW_URL);
                                    ui.end_row();
                                    ui.label(RichText::new("AQW Wiki").weak());
                                    ui.hyperlink_to("aqwwiki.wikidot.com", WIKI_URL);
                                    ui.end_row();
                                    ui.label(RichText::new("BeastQuest").weak());
                                    ui.hyperlink_to(
                                        "Check for new versions",
                                        grimlite_bot::updater::GITHUB_RELEASES_PAGE,
                                    );
                                    ui.end_row();
                                });
                            ui.add_space(crate::theme::Space::XS);
                            if ui
                                .button("Open settings folder")
                                .on_hover_text(
                                    "Shows where BeastQuest keeps its settings and saved proxy",
                                )
                                .clicked()
                            {
                                privacy::open_data_dir();
                            }
                        });
                        ui.add_space(crate::theme::Space::SM);

                        ui.label(
                            RichText::new(
                                "Not affiliated with Artix Entertainment. Third-party clients \
                                 and automation can put an account at risk.",
                            )
                            .small()
                            .color(theme::Palette::TEXT_MUTED),
                        );
                        ui.add_space(crate::theme::Space::XS);

                        CollapsingHeader::new("Licenses")
                            .id_salt("beastquest_about_credits")
                            .show(ui, |ui| {
                                ui.label(format!(
                                    "BeastQuest is built on Grimlite Ri {UPSTREAM_VERSION} by \
                                     Froztt13 and contributors, which keeps Grimlite-Li's bot \
                                     behavior and .gbot format."
                                ));
                                ui.label(
                                    "It runs the game with Ruffle (Ruffle LLC and contributors, \
                                     MIT / Apache-2.0) and the AQW patches from Mugetsu's \
                                     ruffle-aqw. The interface uses egui and wgpu; plugins use \
                                     Lua 5.4 through mlua.",
                                );
                                ui.label(
                                    "License: GPL-3.0-or-later. The full license texts and \
                                     third-party notices are inside the app, under \
                                     Contents/Resources/licenses.",
                                );
                            });
                    });
            },
        );
        self.open = open;
    }
}
