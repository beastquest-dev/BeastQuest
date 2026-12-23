//! Maid Remake packet handlers mirroring `Grimlite-Li/Grimoire/Networking/Handlers/Maid/`.
//! Each handler owns its own packet parsing and logic; `MaidPacketRouter` dispatches inbound traffic.

pub mod anims;
pub mod cell_jumper;
pub mod copy_walk;
pub mod join_map;
pub mod party;
pub mod warning_msg;

use crate::Bot;
use crate::capture::{Interceptor, MessageInfo};
use parking_lot::RwLock;
use std::sync::Weak;

/// Central `CaptureProxy` interceptor for all Maid Remake packet handlers.
#[derive(Default)]
pub struct MaidPacketRouter {
    bot: RwLock<Option<Weak<Bot>>>,
    party: party::PartyGuard,
}

impl MaidPacketRouter {
    pub fn attach_bot(&self, weak: Weak<Bot>) {
        *self.bot.write() = Some(weak);
    }
}

impl Interceptor for MaidPacketRouter {
    fn intercept(&self, message: &mut MessageInfo, outbound: bool) {
        if outbound {
            return;
        }
        let Some(bot) = self.bot.read().as_ref().and_then(Weak::upgrade) else {
            return;
        };

        if !bot.maid.is_running() {
            return;
        }

        // Party invitations and /p party commands: only while the Follower runs, and only from
        // the leader the owner named (`party.rs` checks both again on its own).
        self.party.on_invitation(&bot, message);
        self.party.on_chat(&bot, &message.content);

        let raw = &message.content;
        if raw.starts_with("%xt%") {
            // Only parse fields for commands the Maid router actually handles.
            let Some(cmd) = raw.split('%').nth(2) else {
                return;
            };
            match cmd {
                "uotls" => {
                    if bot.maid.is_unfollow() {
                        return;
                    }
                    let parts: Vec<&str> = raw.split('%').collect();
                    let cfg = bot.maid.config();
                    cell_jumper::handle(&bot, &cfg, &parts);
                    if cfg.copy_walk && !bot.maid.is_on_pause() {
                        copy_walk::handle(&bot, &cfg, &parts);
                    }
                }
                "exitArea" => {
                    // %xt%exitArea%-1%<uid>%<username>%
                    if bot.maid.is_unfollow() || bot.maid.is_on_pause() {
                        return;
                    }
                    let target = bot.maid.follow_target();
                    let target = target.trim();
                    if target.is_empty() {
                        return;
                    }
                    let parts: Vec<&str> = raw.split('%').collect();
                    if parts
                        .get(5)
                        .is_some_and(|u| u.trim().eq_ignore_ascii_case(target))
                    {
                        let target_name = target.to_string();
                        let b = std::sync::Arc::clone(&bot);
                        let _ = std::thread::Builder::new()
                            .name("maid-follow-map".into())
                            .spawn(move || {
                                if let Some(flash) = b.flash() {
                                    let snap = b.player_snapshot();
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
                                                &[
                                                    crate::host::FlashArg::from(snap.cell.as_str()),
                                                    crate::host::FlashArg::from(pad),
                                                ],
                                            );
                                            std::thread::sleep(std::time::Duration::from_millis(250));
                                        }
                                    }
                                }
                                let pkt = format!("%xt%zm%cmd%1%goto%{target_name}%");
                                let _ = b.capture.send_to_server(&pkt);
                            });
                    }
                }
                "server" => {
                    if !raw.contains("You joined ") {
                        return;
                    }
                    let cfg = bot.maid.config();
                    join_map::handle(&bot, &cfg, raw);
                }
                "warning" => {
                    let parts: Vec<&str> = raw.split('%').collect();
                    let cfg = bot.maid.config();
                    warning_msg::handle(&bot, &cfg, &parts);
                }
                _ => {}
            }
        } else if raw.trim_start().starts_with('{') {
            if !raw.contains("\"ct\"") {
                return;
            }
            let cfg = bot.maid.config();
            anims::handle(&bot, &cfg, message);
        }
    }
}
