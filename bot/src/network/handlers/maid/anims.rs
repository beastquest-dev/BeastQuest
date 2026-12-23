//! Maid Remake `ct` JSON packet handler for:
//! - Special Anims message triggers (`cbSpecialAnims` + `tbSpecialMsg`, with optional `|1`/`|2` parity)
//! - Maid Anti-Counter (`"prepares a counter attack"`, `"Counter Attack"` aura--)
//! - Gramiel Safeguard drain target lock (`"Gramiel attempts to drain"`)

use crate::Bot;
use crate::capture::MessageInfo;
use crate::engine::maid::MaidConfig;
use serde_json::Value;
use std::sync::Arc;

pub fn handle(bot: &Arc<Bot>, cfg: &MaidConfig, message: &MessageInfo) {
    let raw = &message.content;
    if !raw.contains("\"ct\"") {
        return;
    }
    let Some(json) = message.parsed_json() else {
        return;
    };
    let Some(obj) = json.pointer("/b/o") else {
        return;
    };
    if obj.get("cmd").and_then(Value::as_str) != Some("ct") {
        return;
    }

    // 1. Inspect `anims` array
    if let Some(anims) = obj.get("anims").and_then(Value::as_array) {
        let special_triggers = if cfg.special_anims {
            cfg.parsed_special_triggers()
        } else {
            Vec::new()
        };

        for anim in anims {
            let Some(msg) = anim.get("msg").and_then(Value::as_str) else {
                continue;
            };
            let msg_lower = msg.to_ascii_lowercase();

            // Maid Anti-Counter: "prepares a counter attack"
            if cfg.anti_counter && msg_lower.contains("prepares a counter attack") {
                bot.maid.trigger_counter_pause(bot, 1500);
            }

            // Gramiel drain lock
            if msg_lower.contains("gramiel attempts to drain") {
                bot.maid.trigger_gramiel_drain_lock(bot);
            }

            if let Some(trigger) = special_triggers
                .iter()
                .find(|t| msg_lower.contains(&t.text))
            {
                let mon_id: i32 = anim
                    .get("tInf")
                    .and_then(Value::as_str)
                    .and_then(|s| s.split(':').nth(1))
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                bot.maid
                    .on_special_anim_matched(bot, cfg, trigger, msg, &msg_lower, mon_id);
            }
        }
    }

    // 2. Inspect `a` (auras) array for Anti-Counter (`Counter Attack` aura--)
    if cfg.anti_counter
        && let Some(actions) = obj.get("a").and_then(Value::as_array)
    {
        for act in actions {
            let cmd = act.get("cmd").and_then(Value::as_str).unwrap_or_default();
            if cmd == "aura--" {
                if let Some(name) = act.pointer("/aura/nam").and_then(Value::as_str)
                    && name.eq_ignore_ascii_case("Counter Attack")
                {
                    bot.maid.clear_counter_pause(bot);
                }
            }
        }
    }
}
