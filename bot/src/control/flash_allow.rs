//! `flash.call`: the game functions a script helper may call by name, each with the capability
//! it needs (`docs/CONTROL-PROTOCOL.md` section 7). Everything else is `unsupported`; the
//! reflection bridge and the login functions are never reachable from outside.
//!
//! One allowlist for every caller that names a game function or path: the control server's
//! `flash.call` and a Lua plugin's `flash.call` and `flash.get_object` (`plugins::api`) both
//! go through [`required_cap`], [`check_args`] or [`plugin_refusal`], [`is_email_read`] and
//! [`call_scrubbed`], so nothing either one can reach reads the login form or a credential.

use super::caps::{Cap, Caps};
use super::protocol::{ControlError, ErrorCode};
use super::redact;
use crate::flash::Flash;
use crate::host::{BotError, FlashArg};
use serde_json::Value;

const READS: &[&str] = &[
    "isLoggedIn",
    "IsAfk",
    "username",
    "isMapLoading",
    "getCells",
    "playersInMap",
    "getCellPlayers",
    "getPlayerCellPad",
    "getPosition",
    "getCombatState",
    "isMonsterAvailable",
    "isMonsterAvailableByMonMapId",
    "findHuntCell",
    "hasTarget",
    "getTargetHealth",
    "getAurasValue",
    "getMonstersInCell",
    "getVisibleMonstersInCell",
    "skillAvailable",
    "hasItem",
    "hasTempItem",
    "hasBankItem",
    "isEquipped",
    "isShopLoaded",
    "isQuestLoaded",
    "isQuestCompletedOnce",
    "isQuestAvailable",
    "isQuestInProgress",
    "canCompleteQuest",
    "areServersLoaded",
    "isTemporarilyKicked",
];

const ACTIONS: &[&str] = &[
    "joinMap",
    "moveToCell",
    "walkTo",
    "setSpawnPoint",
    "goTo",
    "attackMonster",
    "attackMonsterByMonMapId",
    "useSkill",
    "forceUseSkill",
    "cancelTarget",
    "cancelAutoAttack",
    "rest",
    "equipItem",
    "equipPotion",
    "loadQuest",
    "acceptQuest",
    "completeQuest",
    "rejectDrop",
    "getMapItem",
    "logout",
    "aggroMonsters",
    "setInfiniteRange",
    "setEnemyMagnet",
    "setLagKiller",
    "setHidePlayers",
    "setDisableAnimations",
    "setSkipCutscenes",
    "setWalkSpeed",
];

/// The capability a function needs, or `None` when it is not offered at all.
pub fn required_cap(name: &str) -> Option<Cap> {
    if READS.contains(&name) || name == "getGameObject" {
        return Some(Cap::Read);
    }
    if ACTIONS.contains(&name) {
        return Some(Cap::Act);
    }
    match name {
        "loadShop" => Some(Cap::Shop),
        "buyItem" | "buyItemQty" | "buyItemQtyById" | "sellItem" | "sellItemQty" => Some(Cap::Trade),
        "transferToBank" | "transferToInv" | "openBank" => Some(Cap::Bank),
        _ => None,
    }
}

/// Every name `flash.call` accepts, for the documentation test.
pub fn allowed_names() -> Vec<&'static str> {
    let mut all: Vec<&'static str> = READS.iter().chain(ACTIONS).copied().collect();
    all.extend([
        "getGameObject",
        "loadShop",
        "buyItem",
        "buyItemQty",
        "buyItemQtyById",
        "sellItem",
        "sellItemQty",
        "transferToBank",
        "transferToInv",
        "openBank",
    ]);
    all
}

/// What a Lua plugin's `flash.call` holds. An approved plugin can already do everything a
/// control client can (protocol section 5, `plugins`), so this grants nothing new; what the
/// shared allowlist takes away from it is every name and path outside the allowlist.
pub fn plugin_caps() -> Caps {
    Caps::of(&[Cap::Read, Cap::Act, Cap::Shop, Cap::Trade, Cap::Bank])
}

/// Path segments that look like a credential or the login form (matched in any case).
const CREDENTIAL_WORDS: [&str; 5] = ["pass", "pword", "token", "login", "mclogin"];
/// Whole segments that lead to the login form without naming it: the stage's `focus` is the
/// text field being typed in, which during a login is the password field
/// (`world.stage.focus.text`). Whether `world` reaches the stage while the login form is up is
/// unconfirmed against the live game; the route is refused either way, and no BeastQuest or
/// helper read uses it.
const LOGIN_FORM_ROUTES: [&str; 1] = ["focus"];

/// Why a game call was refused. A log line built from it names the call and, for a read, the
/// path; never an argument's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The name is not on the allowlist (the login functions, the reflection bridge, anything
    /// unknown), or it needs a capability the caller does not hold.
    NotOffered,
    /// A text argument holds `%`, `<`, `>` or a control character.
    UnsafeText,
    /// `getGameObject` without exactly one path string.
    NotOnePath,
    /// A path outside `world.` and the listed extra paths.
    OutsideWorld,
    /// A path with a segment that looks like a credential or the login form.
    Credential,
}

impl Refusal {
    /// Plain words for a log line.
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::NotOffered => "not on the game call allowlist",
            Refusal::UnsafeText => "a text argument holds %, <, > or a control character",
            Refusal::NotOnePath => "getGameObject takes one path string",
            Refusal::OutsideWorld => "reads only paths under world. and a few listed ui. and uoPref. paths",
            Refusal::Credential => "the path looks like a credential or the login form",
        }
    }

    /// The control server's answer for this refusal (`path` is the asked path, for reads).
    fn to_error(self, name: &str, path: &str) -> ControlError {
        match self {
            Refusal::NotOffered => {
                ControlError::new(ErrorCode::Unsupported, format!("`{name}` is not offered to clients"))
            }
            Refusal::UnsafeText => {
                ControlError::bad_request("text arguments may not hold %, <, > or control characters")
            }
            Refusal::NotOnePath => ControlError::bad_request("getGameObject takes one path string"),
            Refusal::OutsideWorld => ControlError::new(
                ErrorCode::Forbidden,
                format!(
                    "getGameObject reads only paths under world. and a few listed ui. and uoPref. paths (asked for `{}`)",
                    path.trim()
                ),
            ),
            Refusal::Credential => {
                ControlError::new(ErrorCode::Forbidden, format!("getGameObject may not read `{}`", path.trim()))
            }
        }
    }
}

/// `getGameObject` reads only under `world.` (plus the exact few paths in
/// `script_cmds::EXTRA_OBJECT_PATHS`), and never a path that looks like a credential.
fn path_refusal(path: &str) -> Option<Refusal> {
    let path = path.trim();
    if super::script_cmds::EXTRA_OBJECT_PATHS.contains(&path) {
        return None;
    }
    if !path.starts_with("world.") {
        return Some(Refusal::OutsideWorld);
    }
    let credential = super::bridge::segments(path).any(|seg| {
        let secret = super::bridge::names_a_secret(seg);
        let seg = seg.to_ascii_lowercase();
        secret
            || CREDENTIAL_WORDS.iter().any(|b| seg.contains(b)) || LOGIN_FORM_ROUTES.contains(&seg.as_str())
    });
    credential.then_some(Refusal::Credential)
}

/// `getGameObject` reads only under `world.` (plus the exact few paths in
/// `script_cmds::EXTRA_OBJECT_PATHS`), and never a path that looks like a credential.
pub fn check_object_path(path: &str) -> Result<(), ControlError> {
    match path_refusal(path) {
        None => Ok(()),
        Some(r) => Err(r.to_error("getGameObject", path)),
    }
}

/// Text that could carry a second game message, or break a line.
fn unsafe_text(s: &str) -> bool {
    s.chars().any(|c| c.is_control() || matches!(c, '%' | '<' | '>'))
}

/// The path a `getGameObject` call asks for, when it has exactly one path string.
pub fn read_path<'a>(name: &str, args: &'a [FlashArg]) -> Option<&'a str> {
    match (name, args) {
        ("getGameObject", [FlashArg::String(path)]) => Some(path),
        _ => None,
    }
}

/// The argument checks every allowlisted call passes: no text argument that could carry a
/// second game message, and `getGameObject` only with one path [`check_object_path`] allows.
fn args_refusal(name: &str, args: &[FlashArg]) -> Option<Refusal> {
    // Text arguments reach game code that may build a game message from them.
    if args.iter().any(|a| matches!(a, FlashArg::String(s) if unsafe_text(s))) {
        return Some(Refusal::UnsafeText);
    }
    if name != "getGameObject" {
        return None;
    }
    match read_path(name, args) {
        Some(path) => path_refusal(path),
        None => Some(Refusal::NotOnePath),
    }
}

/// The control server's argument checks for an allowlisted name (the name and capability are
/// checked first, by [`required_cap`]).
pub fn check_args(name: &str, args: &[FlashArg]) -> Result<(), ControlError> {
    match args_refusal(name, args) {
        None => Ok(()),
        Some(r) => Err(r.to_error(name, read_path(name, args).unwrap_or_default())),
    }
}

/// Why a Lua plugin's game call is refused, or `None` when it may go ahead: the same name
/// allowlist and path rules as the control server, with [`plugin_caps`] in place of a
/// connection's capabilities.
///
/// The text rule applies to a plugin's `getGameObject` path only. It keeps a control client
/// that may not send raw packets from building a game message out of a text argument; a
/// plugin already sends raw packets (`packet.send_server`) and passes any text through its
/// typed `player` functions, so for its other arguments the rule would guard nothing and only
/// refuse calls that worked (an item name holding `%` or `<`).
pub fn plugin_refusal(name: &str, args: &[FlashArg]) -> Option<Refusal> {
    match required_cap(name) {
        Some(cap) if plugin_caps().has(cap) => match name {
            "getGameObject" => args_refusal(name, args),
            _ => None,
        },
        _ => Some(Refusal::NotOffered),
    }
}

/// A read of the account email: answered empty without a game call, under any role and for
/// plugins too (owner's rule 20261220).
pub fn is_email_read(name: &str, args: &[FlashArg]) -> bool {
    read_path(name, args).is_some_and(redact::is_email_path)
}

/// Makes one call that already passed the checks above. A parent object
/// (`world.myAvatar.objData`) would carry the email and any password field: they come back
/// emptied.
pub fn call_scrubbed(flash: &Flash, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
    let out = flash.call_str(name, args)?;
    Ok(redact::scrub_game_value(&out))
}

/// Converts the request's `args` into game call arguments.
pub fn to_flash_args(args: Option<&Value>) -> Result<Vec<FlashArg>, ControlError> {
    let Some(args) = args else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = args else {
        return Err(ControlError::bad_request("`args` must be a list"));
    };
    items
        .iter()
        .map(|v| match v {
            Value::Null => Ok(FlashArg::Null),
            Value::Bool(b) => Ok(FlashArg::Bool(*b)),
            Value::Number(n) => Ok(FlashArg::Number(n.as_f64().unwrap_or(0.0))),
            Value::String(s) => Ok(FlashArg::String(s.clone())),
            _ => Err(ControlError::bad_request(
                "`args` may hold only strings, numbers, booleans or null",
            )),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reflection_bridge_and_login_are_never_offered() {
        for name in [
            "login",
            "clickServer",
            "connectServer",
            "relogin",
            "resetServers",
            "hostInfo",
            "loadClient",
            "setGameObject",
            "callGameFunction",
            "callGameFunction0",
            "isNull",
            "setLagKillerImage",
            "setFPS",
            "getPlayerState",
        ] {
            assert_eq!(required_cap(name), None, "{name}");
        }
        assert_eq!(required_cap("loadShop"), Some(Cap::Shop));
        assert_eq!(required_cap("hasTarget"), Some(Cap::Read));
    }

    #[test]
    fn object_reads_stay_under_world_and_away_from_credentials() {
        assert!(check_object_path("world.myAvatar.objData.intGold").is_ok());
        assert!(check_object_path("ui.monsterIcon.redX.visible").is_ok());
        assert!(check_object_path("uoPref.bWhisper").is_ok());
        for bad in [
            "mcLogin.pi.text",
            "Game.loginInfo.strPassword",
            "world.loginInfo.strPassword",
            "world.myAvatar.token",
            "world.x.sPassword",
            "ui.mcPopup",
            "ui.mcInterface.mcGold.strGold.text",
            "uoPref.bWhisper.x",
            "sfc.myUserName",
            "stage.frameRate",
            "world.stage.focus.text",
            "world.rootClass.stage.focus.text",
            "world.myAvatar.pMC.stage.FOCUS",
        ] {
            assert!(check_object_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_session_or_auth_key_is_never_read_by_its_path() {
        for bad in [
            "world.sessionKey",
            "world.myAvatar.objData.authKey",
            "world.myAvatar.objData.AuthKey",
            "world.api_key",
            "world.clientSecret",
            "world.cookies",
            "world.emailSessionKey",
            "world[\"authKey\"]",
            "world.x['sessionKey']",
            "world.x[ sessionKey ]",
        ] {
            assert!(check_object_path(bad).is_err(), "{bad}");
            for name in ["getGameObject", "setGameObject", "callGameFunction", "callGameFunction0", "isNull"] {
                let args = [FlashArg::String(bad.into())];
                assert!(crate::control::bridge::check(name, &args).is_err(), "{name} {bad}");
            }
        }
        for fine in ["world.author", "world.myAvatar.objData.strEmail", "world.map.sector"] {
            assert!(check_object_path(fine).is_ok(), "{fine}");
        }
        for fine in ["world.myAvatar.passives", "world.compass", "world.myAvatar.objData.strEmail"] {
            assert!(crate::control::bridge::check("getGameObject", &[FlashArg::String(fine.into())]).is_ok(), "{fine}");
        }
        // A map may be called anything.
        let join = [FlashArg::String("world.gotoTown".into()), FlashArg::String("secretsession".into())];
        assert!(crate::control::bridge::check("callGameFunction", &join).is_ok());
    }

    #[test]
    fn plugins_and_control_clients_share_one_allowlist() {
        // Every path rule is the same rule for both.
        for path in [
            "world.myAvatar.objData.intGold",
            "world.myAvatar.objData",
            "ui.monsterIcon.redX.visible",
            "uoPref.bWhisper",
            "mcLogin.pi.text",
            "mcLogin.ni.text",
            "Game.loginInfo.strPassword",
            "world.loginInfo.strPassword",
            "world.rootClass.mcLogin.pi.text",
            "world.myAvatar.strToken",
            "world.x[pword]",
            "ui.mcPopup",
            " world.x.sPass",
            "world.stage.focus.text",
        ] {
            let args = [FlashArg::String(path.into())];
            assert_eq!(
                plugin_refusal("getGameObject", &args).is_none(),
                check_object_path(path).is_ok(),
                "{path}"
            );
            assert_eq!(check_args("getGameObject", &args).is_ok(), check_object_path(path).is_ok(), "{path}");
        }
        // Every name a control client may call, a plugin may call; every other name is refused.
        for name in allowed_names() {
            let cap = required_cap(name).expect("allowlisted");
            assert!(plugin_caps().has(cap), "{name} needs {cap}, which plugins already hold");
            let args = if name == "getGameObject" { vec![FlashArg::String("world.map".into())] } else { vec![] };
            assert_eq!(plugin_refusal(name, &args), None, "{name}");
        }
        for name in ["login", "relogin", "connectServer", "clickServer", "setGameObject", "callGameFunction", "getPlayerState", "x"] {
            assert_eq!(plugin_refusal(name, &[]), Some(Refusal::NotOffered), "{name}");
        }
        // No capability a plugin did not have: no raw packets through here, no script or
        // plugin-loading rights.
        for cap in [Cap::PacketSend, Cap::Plugins, Cap::Script, Cap::PacketsRead] {
            assert!(!plugin_caps().has(cap), "{cap}");
        }
        // The text rule holds for every control client, and for a plugin's paths. A plugin's
        // other text arguments pass: it already sends raw packets, so the rule guards nothing.
        let injected = [FlashArg::String("Frogzard%xt%zm%message%1%hi%zone%".into())];
        assert!(check_args("attackMonster", &injected).is_err());
        assert_eq!(plugin_refusal("attackMonster", &injected), None);
        for path in ["world.a%xt%zm%", "world.<a>", "world.a\n"] {
            let args = [FlashArg::String(path.into())];
            assert_eq!(plugin_refusal("getGameObject", &args), Some(Refusal::UnsafeText), "{path:?}");
            assert!(check_args("getGameObject", &args).is_err(), "{path:?}");
        }
        // Email reads are answered empty for both, whatever the depth.
        assert!(is_email_read("getGameObject", &[FlashArg::String("world.myAvatar.objData.strEmail".into())]));
        assert!(!is_email_read("getGameObject", &[FlashArg::String("world.myAvatar.objData".into())]));
    }
}
