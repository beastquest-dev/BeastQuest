//! The fixed game messages and game settings a script helper may use without `packet.send`
//! (protocol section 7). The server builds every message itself from checked values: no client
//! text reaches the game server, and nothing here can name a shop, a trade or a login.

use super::protocol::ControlError;

/// The six social switches (`uoPref`) CoreBots turns off and on again.
pub const UOPREF_KEYS: [&str; 6] = ["bGoto", "bParty", "bFriend", "bDuel", "bGuild", "bWhisper"];

/// `getGameObject` paths outside `world.` a script helper may read, matched exactly.
pub const EXTRA_OBJECT_PATHS: [&str; 8] = [
    "ui.mcPopup.currentLabel",
    "ui.monsterIcon.redX.visible",
    "uoPref.bGoto",
    "uoPref.bParty",
    "uoPref.bFriend",
    "uoPref.bDuel",
    "uoPref.bGuild",
    "uoPref.bWhisper",
];

/// The game's own "Lite" settings (`litePreference.data.<flag>`), from Skua's `ScriptLite`.
/// `termsAgree` is left out: agreeing to terms is the owner's to do.
const LITE_TOP: &[&str] = &[
    "bDebugger",
    "bHideUI",
    "bMonsType",
    "bSmoothBG",
    "bUntargetSelf",
    "bUntargetDead",
    "bCustomDrops",
    "bQuestLog",
    "bBattlepet",
    "bCachePlayers",
    "bChatFilter",
    "bChatUI",
    "bAuras",
    "bColorSets",
    "bDraggable",
    "bDisChatScroll",
    "bDisDmgDisplay",
    "bDisSoundFX",
    "bDisQPopup",
    "bDisQTracker",
    "bQuestPin",
    "bQuestNotif",
    "bSkillCD",
    "bDisGround",
    "bDisHealBubble",
    "bDisAuraAnim",
    "bHideNames",
    "bDisDmgStrobe",
    "bDisMonAnim",
    "bDisSelfMAnim",
    "bDisSkillAnim",
    "bDisWepAnim",
    "bFreezeMons",
    "bHideMons",
    "bHidePlayers",
    "bReaccept",
    "bCharSelect",
];

/// The Lite settings kept under `litePreference.data.dOptions`.
const LITE_OPTIONS: &[&str] = &[
    "debugPacket",
    "disRed",
    "vanishMsg",
    "timeStamps",
    "disBlue",
    "chatMinimal",
    "chatScroll",
    "disAuraTips",
    "disAuraText",
    "invertMenu",
    "warnDecline",
    "hideDrop",
    "hideTemp",
    "openMenu",
    "dragMode",
    "lockMode",
    "animSelf",
    "wepSelf",
    "showNames",
    "showShadows",
    "hideGuild",
    "hideSelf",
    "groundSelf",
    "auraAnimSelf",
];

/// Every Lite flag name `options.lite` takes.
pub fn lite_flags() -> impl Iterator<Item = &'static str> {
    LITE_TOP.iter().chain(LITE_OPTIONS).copied()
}

/// The game object path that holds a Lite flag, or `None` for a name not on the list.
pub fn lite_path(flag: &str) -> Option<String> {
    if LITE_TOP.contains(&flag) {
        Some(format!("litePreference.data.{flag}"))
    } else if LITE_OPTIONS.contains(&flag) {
        Some(format!("litePreference.data.dOptions.{flag}"))
    } else {
        None
    }
}

/// Chat channels `chat.local` may show a line on. `moderator` is left out so a helper can't
/// make a line look like it came from AQW staff.
pub const LOCAL_CHAT_CHANNELS: [&str; 4] = ["server", "event", "warning", "guild"];

const MAX_CHAT_TEXT: usize = 500;
const MAX_CHAT_FROM: usize = 32;

/// Text that will sit inside a `%`-separated game message: no separators, no line breaks.
fn check_field(what: &str, text: &str, max: usize) -> Result<(), ControlError> {
    if text.is_empty() {
        return Err(ControlError::bad_request(format!("`{what}` is empty")));
    }
    if text.chars().count() > max {
        return Err(ControlError::bad_request(format!("`{what}` is longer than {max} characters")));
    }
    if text.chars().any(|c| c == '%' || c == '~' || c.is_control()) {
        return Err(ControlError::bad_request(format!(
            "`{what}` may not hold %, ~ or control characters"
        )));
    }
    Ok(())
}

/// `player.afk_clear`.
pub fn afk_clear() -> String {
    "%xt%zm%afk%1%false%".to_string()
}

/// `map.house`: always the player's own house.
pub fn own_house(username: &str) -> Result<String, ControlError> {
    check_field("username", username, 40)?;
    Ok(format!("%xt%zm%house%1%{username}%"))
}

/// `player.pref`.
pub fn uopref(key: &str, value: bool) -> Result<String, ControlError> {
    if !UOPREF_KEYS.contains(&key) {
        return Err(ControlError::bad_request(format!(
            "`key` must be one of {}",
            UOPREF_KEYS.join(", ")
        )));
    }
    Ok(format!("%xt%zm%cmd%1%uopref%{key}%{value}%"))
}

/// `mail.list`.
pub fn mail_list(uid: i32, cursor: i64) -> Result<String, ControlError> {
    if uid <= 0 {
        return Err(ControlError::bad_request("the player id is not known yet"));
    }
    if cursor < 0 {
        return Err(ControlError::bad_request("`cursor` must be 0 or more"));
    }
    Ok(format!("%xt%zm%mailList%{uid}%{cursor}%"))
}

/// `mail.claim`.
pub fn mail_claim(uid: i32, mail_id: i64) -> Result<String, ControlError> {
    if uid <= 0 {
        return Err(ControlError::bad_request("the player id is not known yet"));
    }
    if mail_id <= 0 {
        return Err(ControlError::bad_request("`id` must be a mail id above 0"));
    }
    Ok(format!("%xt%zm%mailClaim%{uid}%{mail_id}%"))
}

/// `quest.update_client`: the game is told a quest slot holds `value`; the server is not.
pub fn update_quest_client(slot: i64, value: i64) -> Result<String, ControlError> {
    if !(0..=10_000).contains(&slot) {
        return Err(ControlError::bad_request("`slot` must be 0 to 10000"));
    }
    if !(0..=1_000_000).contains(&value) {
        return Err(ControlError::bad_request("`value` must be 0 to 1000000"));
    }
    Ok(serde_json::json!({
        "t": "xt",
        "b": {"r": -1, "o": {"cmd": "updateQuest", "iValue": value, "iIndex": slot}},
    })
    .to_string())
}

/// `chat.local`: a line shown in this game's chat only.
pub fn local_chat(channel: &str, text: &str, from: &str) -> Result<String, ControlError> {
    if !LOCAL_CHAT_CHANNELS.contains(&channel) {
        return Err(ControlError::bad_request(format!(
            "`channel` must be one of {}",
            LOCAL_CHAT_CHANNELS.join(", ")
        )));
    }
    check_field("text", text, MAX_CHAT_TEXT)?;
    check_field("from", from, MAX_CHAT_FROM)?;
    Ok(format!("%xt%chatm%0%{channel}~{text}%{from}%"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_messages_have_the_shapes_corebots_sends() {
        assert_eq!(afk_clear(), "%xt%zm%afk%1%false%");
        assert_eq!(own_house("Hero").unwrap(), "%xt%zm%house%1%Hero%");
        assert_eq!(uopref("bParty", true).unwrap(), "%xt%zm%cmd%1%uopref%bParty%true%");
        assert_eq!(mail_list(42, 0).unwrap(), "%xt%zm%mailList%42%0%");
        assert_eq!(mail_claim(42, 7).unwrap(), "%xt%zm%mailClaim%42%7%");
        assert_eq!(
            local_chat("server", "Done farming", "Helper").unwrap(),
            "%xt%chatm%0%server~Done farming%Helper%"
        );
        let q: serde_json::Value = serde_json::from_str(&update_quest_client(3, 9).unwrap()).unwrap();
        assert_eq!(q["b"]["o"]["cmd"], "updateQuest");
        assert_eq!(q["b"]["o"]["iIndex"], 3);
        assert_eq!(q["b"]["o"]["iValue"], 9);
    }

    #[test]
    fn nothing_outside_the_lists_gets_through() {
        assert!(uopref("bAdmin", true).is_err());
        assert!(own_house("Hero%xt%zm%buyItem").is_err());
        assert!(mail_list(0, 0).is_err());
        assert!(mail_claim(42, -1).is_err());
        assert!(local_chat("moderator", "hi", "Staff").is_err());
        assert!(local_chat("server", "a%xt%zm%message%", "x").is_err());
        assert!(local_chat("server", "two\nlines", "x").is_err());
        assert!(local_chat("server", "hi", "x~y").is_err());
        assert!(update_quest_client(-1, 1).is_err());
        assert_eq!(lite_path("bHideMons").as_deref(), Some("litePreference.data.bHideMons"));
        assert_eq!(lite_path("disRed").as_deref(), Some("litePreference.data.dOptions.disRed"));
        assert_eq!(lite_path("termsAgree"), None);
        assert_eq!(lite_path("strPassword"), None);
        assert_eq!(lite_flags().count(), LITE_TOP.len() + LITE_OPTIONS.len());
    }
}
