//! The runtime guard: blocked shop IDs (`script_library::risk::BLOCKED_SHOP_IDS`) are refused
//! where calls leave the app, whoever asked.
//!
//! Two chokepoints, both installed by `Bot`:
//! - `GuardedHost` wraps the tab's Flash host (`Bot::set_host`), so every game call (the Loader
//!   window, `.gbot` steps, Lua plugins, control clients) is checked before it reaches the game.
//!   It also applies the bridge rules (`super::bridge`): the game password is never read back,
//!   the server list is never changed and the wallpaper is only ever a picture.
//! - `check_packet` runs in `CaptureProxy` on every outgoing game message and on every raw send,
//!   so a shop opened any other way (a raw packet, the packet tamperer, the game's own code
//!   called through a reflection bridge) is dropped before it reaches the server.

use crate::host::{BotError, FlashArg, FlashHost};
use crate::log::LogBuffer;
use crate::options::{NORMAL_WALK_SPEED, OptionField, OptionsStore};
use crate::script_library::risk::blocked_shop;
use std::sync::Arc;

/// Every refusal message starts with this, so callers can tell a refusal from a failure.
pub const BLOCKED_PREFIX: &str = "blocked: ";

fn refusal(id: i32, how: &str) -> String {
    let reason = blocked_shop(id).map_or("", |b| b.reason);
    format!("{BLOCKED_PREFIX}{how} shop {id} was refused. {reason}")
}

/// ECMAScript `ToNumber` of a string, which is what AS3 `int(text)` starts from: surrounding
/// white space is ignored, empty text is 0, `0x` hex and exponents are read. `None` is NaN.
pub(crate) fn js_string_to_number(text: &str) -> Option<f64> {
    let t = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if t.is_empty() {
        return Some(0.0);
    }
    let (negative, unsigned) = match t.as_bytes()[0] {
        b'-' => (true, &t[1..]),
        b'+' => (false, &t[1..]),
        _ => (false, t),
    };
    let sign = if negative { -1.0 } else { 1.0 };
    if unsigned == "Infinity" {
        return Some(sign * f64::INFINITY);
    }
    if let Some(hex) = unsigned.strip_prefix("0x").or_else(|| unsigned.strip_prefix("0X")) {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let value = hex
            .bytes()
            .fold(0.0_f64, |acc, b| acc * 16.0 + f64::from((b as char).to_digit(16).unwrap_or(0)));
        return Some(sign * value);
    }
    // Decimal: digits, an optional fraction and an optional exponent, nothing else.
    let folded = fold_unicode_digits(unsigned);
    let bytes = folded.as_bytes();
    let mut i = 0;
    let int_digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    i += int_digits;
    let mut frac_digits = 0;
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        frac_digits = bytes[i..].iter().take_while(|b| b.is_ascii_digit()).count();
        i += frac_digits;
    }
    if int_digits + frac_digits == 0 {
        return None;
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(bytes.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        let exp_digits = bytes[j..].iter().take_while(|b| b.is_ascii_digit()).count();
        if exp_digits == 0 {
            return None;
        }
        i = j + exp_digits;
    }
    if i != bytes.len() {
        return None;
    }
    folded.parse::<f64>().ok().map(|v| sign * v)
}

/// ECMAScript `ToInt32`, what AS3 `int(number)` does: drop the fraction, wrap modulo 2^32.
pub(crate) fn to_int32(n: f64) -> i32 {
    if !n.is_finite() {
        return 0;
    }
    let wrapped = n.trunc().rem_euclid(4_294_967_296.0);
    // In [0, 2^32): exact in f64, so the casts keep every bit.
    (wrapped as u32) as i32
}

fn json_to_number(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Null => Some(0.0),
        serde_json::Value::Bool(b) => Some(f64::from(u8::from(*b))),
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => js_string_to_number(s),
        _ => None,
    }
}

/// The number the game sees when it reads `arg` as an `int`, or `None` when it reads 0 from
/// something that is not a number at all (text like a name, an object).
fn as3_number(arg: &FlashArg) -> Option<f64> {
    match arg {
        FlashArg::Null => Some(0.0),
        FlashArg::Bool(b) => Some(f64::from(u8::from(*b))),
        FlashArg::Number(n) => Some(*n),
        FlashArg::String(s) => js_string_to_number(s),
        FlashArg::Json(v) => json_to_number(v),
    }
}

fn canonical_text_int(s: &str) -> Option<i32> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    let plain = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'));
    if plain { s.parse::<i32>().ok() } else { None }
}

fn canonical_number_int(n: f64) -> Option<i32> {
    (n.is_finite() && n.fract() == 0.0 && n >= f64::from(i32::MIN) && n <= f64::from(i32::MAX))
        .then_some(n as i32)
}

/// A plain whole number in `i32` range, written the one obvious way (`5`, `"5"`), or `None`.
fn canonical_int(arg: &FlashArg) -> Option<i32> {
    match arg {
        FlashArg::Number(n) => canonical_number_int(*n),
        FlashArg::String(s) => canonical_text_int(s),
        FlashArg::Json(serde_json::Value::Number(n)) => n
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .or_else(|| n.as_f64().and_then(canonical_number_int)),
        FlashArg::Json(serde_json::Value::String(s)) => canonical_text_int(s),
        _ => None,
    }
}

/// The shop and trade functions and which of their arguments the game reads as `int`; the
/// shop ID, when they take one, is the first of those.
const SHOP_INT_ARGS: &[(&str, &[usize], bool)] = &[
    ("loadShop", &[0], true),
    ("buyItem", &[0], true),
    ("buyItemQty", &[1], false),
    ("buyItemQtyById", &[0, 1, 2], false),
];

fn not_plain(name: &str, index: usize) -> String {
    format!(
        "{BLOCKED_PREFIX}{name} was refused: argument {} must be a plain whole number.",
        index + 1
    )
}

/// Checks one game call by name and arguments. `Err` holds the reason, starting with
/// `BLOCKED_PREFIX`.
///
/// The game reads shop numbers with AS3 `int()`, which wraps, truncates and reads hex, so a
/// shop or trade function gets only plain whole numbers in range, and a reflection call into
/// shop code is compared after that same coercion.
pub fn check_flash_call(name: &str, args: &[FlashArg]) -> Result<(), String> {
    if matches!(name, "joinMap" | "moveToCell") {
        if args.iter().any(|a| matches!(a, FlashArg::String(s) if has_packet_delimiter(s))) {
            return Err(format!("{BLOCKED_PREFIX}{name} cannot contain '%' or control characters."));
        }
    }
    if name == "sellItemQty" {
        return match args {
            [FlashArg::String(item), FlashArg::Number(n)]
                if !item.trim().is_empty() && canonical_number_int(*n).is_some_and(|qty| qty > 0) => Ok(()),
            _ => Err(format!("{BLOCKED_PREFIX}sellItemQty needs an item name and a positive whole quantity.")),
        };
    }
    if let Some((_, positions, names_shop)) = SHOP_INT_ARGS.iter().find(|(n, ..)| *n == name) {
        let mut values = Vec::with_capacity(positions.len());
        for &i in *positions {
            let value = args.get(i).and_then(canonical_int).ok_or_else(|| not_plain(name, i))?;
            values.push(value);
        }
        if *names_shop && let Some(id) = values.first().copied().filter(|id| blocked_shop(*id).is_some()) {
            return Err(refusal(id, "Opening"));
        }
        return Ok(());
    }
    if matches!(name, "callGameFunction" | "callGameFunction0") {
        let shop_path = matches!(args.first(), Some(FlashArg::String(p)) if p.to_ascii_lowercase().contains("shop"));
        if shop_path {
            for (i, arg) in args.iter().enumerate().skip(1) {
                let Some(n) = as3_number(arg) else { continue };
                let id = to_int32(n);
                if blocked_shop(id).is_some() {
                    return Err(refusal(id, "Opening"));
                }
                if canonical_int(arg).is_none() && !matches!(arg, FlashArg::String(s) if s.trim().is_empty()) {
                    return Err(not_plain(name, i));
                }
            }
        }
    }
    Ok(())
}

fn find_ascii_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

/// Maps common Unicode decimal digits (Arabic-Indic, Extended Arabic-Indic, Fullwidth, etc.)
/// to ASCII `'0'..='9'` so numeric guards see the same value a Unicode-aware server parser may.
fn fold_unicode_digit(c: char) -> char {
    match c as u32 {
        0x0660..=0x0669 => char::from(b'0' + (c as u32 - 0x0660) as u8),
        0x06F0..=0x06F9 => char::from(b'0' + (c as u32 - 0x06F0) as u8),
        0xFF10..=0xFF19 => char::from(b'0' + (c as u32 - 0xFF10) as u8),
        0x0966..=0x096F => char::from(b'0' + (c as u32 - 0x0966) as u8),
        _ => c,
    }
}

fn fold_unicode_digits(s: &str) -> String {
    if s.is_ascii() {
        return s.to_owned();
    }
    s.chars().map(fold_unicode_digit).collect()
}

/// Checks whether a string argument contains a delimiter or control character that could split
/// an outgoing game packet (`%` or any control char).
fn has_packet_delimiter(s: &str) -> bool {
    s.contains('%') || s.chars().any(char::is_control)
}

/// A field of a game message read the way the receiving side may read it: `None` when it
/// is not a number at all (empty, a name).
fn message_number(field: &str) -> Option<i32> {
    if field.trim().is_empty() {
        return None;
    }
    js_string_to_number(field).map(to_int32)
}

/// Checks one outgoing game message. `%xt%zm%loadShop%<room>%<shop>%` and
/// `%xt%zm%buyItem%<room>%<item>%<shop>%...` are refused when a number after the room is a
/// blocked shop ID (a lone number is taken as the shop). A JSON message that names `loadShop`
/// is refused when any number in it is a blocked shop ID. Numbers are compared after the
/// same reading the game gives them (sign, leading zeros, fractions, hex, 32-bit wrap).
pub fn check_packet(packet: &[u8]) -> Result<(), String> {
    // Most messages name neither and hold no escapes: they need no decoding.
    let escaped = packet.contains(&b'\\') || packet.windows(2).any(|w| w == b"&#");
    if !escaped && find_ascii_ci(packet, b"loadshop").is_none() && find_ascii_ci(packet, b"buyitem").is_none() {
        return Ok(());
    }
    for message in packet_messages(&String::from_utf8_lossy(packet)) {
        check_one_message(&message)?;
    }
    Ok(())
}

/// The game messages in a raw packet, each as the receiving side reads it. This is the one
/// reader of raw packets: the shop check, the provoke check and the script preview use it.
///
/// Messages end at a NUL. A `%xt%...%` message also ends with its line and is kept as it is
/// written. In any other shape (JSON, XML) a line break is only space between two fields, and
/// escapes such as `\u006c` or `&#108;` are decoded. Such a message is read whole, with any
/// line in it that starts with `%`, because that line may be the middle of one of its fields.
/// It starts with a space, so it is never taken for a `%xt%` message.
pub(crate) fn packet_messages(packet: &str) -> Vec<String> {
    let mut out = Vec::new();
    for chunk in packet.split('\0') {
        let lines = || chunk.split(['\n', '\r']).map(str::trim).filter(|l| !l.is_empty());
        out.extend(lines().filter(|l| l.starts_with('%')).map(str::to_owned));
        if lines().any(|l| !l.starts_with('%')) {
            let whole: Vec<&str> = lines().collect();
            out.push(format!(" {}", decode_escapes(&whole.join(" "))));
        }
    }
    out
}

/// Every name in a raw packet, in lower case: the fields of a `%xt%` message, the words of any
/// other shape.
pub(crate) fn packet_words(packet: &str) -> Vec<String> {
    let mut out = Vec::new();
    for message in packet_messages(packet) {
        let lower = message.to_ascii_lowercase();
        if lower.starts_with('%') {
            out.extend(lower.split('%').map(|f| f.trim().to_owned()));
        } else {
            out.extend(lower.split(|c: char| !c.is_alphanumeric() && c != '_').map(str::to_owned));
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

/// Decodes JSON string escapes and XML character numbers. It works on the text and not on a
/// parsed value, so a repeated key or broken JSON hides nothing.
fn decode_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['\\', '&']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let (ch, used) = if rest.starts_with('&') { xml_number(rest) } else { json_escape(rest) };
        out.push(ch);
        rest = &rest[used..];
    }
    out.push_str(rest);
    out
}

/// The character a JSON escape at the start of `text` stands for, and its length in bytes.
fn json_escape(text: &str) -> (char, usize) {
    match text[1..].chars().next() {
        Some('u') => match text.get(2..6).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit())) {
            Some(hex) => {
                let code = u32::from_str_radix(hex, 16).unwrap_or(0xfffd);
                (char::from_u32(code).unwrap_or('\u{fffd}'), 6)
            }
            None => ('\\', 1),
        },
        Some('n' | 'r' | 't' | 'b' | 'f') => (' ', 2),
        Some(c) => (c, 1 + c.len_utf8()),
        None => ('\\', 1),
    }
}

/// The character `&#108;` or `&#x6c;` at the start of `text` stands for, and its length in bytes.
fn xml_number(text: &str) -> (char, usize) {
    let decoded = text.strip_prefix("&#").and_then(|body| {
        let end = body.find(';')?;
        let number = &body[..end];
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        Some((char::from_u32(code.ok()?)?, end + 3))
    });
    decoded.unwrap_or(('&', 1))
}

fn check_one_message(trimmed: &str) -> Result<(), String> {
    let lower = trimmed.to_ascii_lowercase();
    if !lower.contains("loadshop") && !lower.contains("buyitem") {
        return Ok(());
    }
    if trimmed.starts_with('%') {
        let parts: Vec<&str> = trimmed.split('%').map(str::trim).collect();
        let Some(at) = parts.iter().position(|p| {
            p.eq_ignore_ascii_case("loadshop") || p.eq_ignore_ascii_case("buyitem")
        }) else {
            return Ok(());
        };
        let numbers: Vec<i32> = parts[at + 1..].iter().filter_map(|p| message_number(p)).collect();
        let shop_numbers: &[i32] = if numbers.len() <= 1 { &numbers } else { &numbers[1..] };
        if let Some(id) = shop_numbers.iter().copied().find(|id| blocked_shop(*id).is_some()) {
            return Err(refusal(id, "A game message opening"));
        }
        return Ok(());
    }
    // Any other shape (JSON, XML): every number-like run in it counts.
    let mut token = String::new();
    let flush = |token: &mut String| -> Result<(), String> {
        if token.is_empty() {
            return Ok(());
        }
        let mut candidates: Vec<i32> = js_string_to_number(token).map(to_int32).into_iter().collect();
        // A run the number reader rejects (`1-2`) still has its digit runs checked.
        candidates.extend(
            token
                .split(|c: char| !c.is_ascii_digit())
                .filter(|d| !d.is_empty())
                .filter_map(|d| js_string_to_number(d).map(to_int32)),
        );
        token.clear();
        match candidates.into_iter().find(|id| blocked_shop(*id).is_some()) {
            Some(id) => Err(refusal(id, "A game message opening")),
            None => Ok(()),
        }
    };
    for raw_ch in trimmed.chars().chain(std::iter::once(' ')) {
        let ch = fold_unicode_digit(raw_ch);
        let numeric = ch.is_ascii_digit() || matches!(ch, '.' | '-' | '+' | 'e' | 'E');
        if numeric && (ch.is_ascii_digit() || !token.is_empty() || matches!(ch, '-' | '+' | '.')) {
            token.push(ch);
        } else {
            flush(&mut token)?;
        }
    }
    Ok(())
}

/// The option a game call sets, and to what.
pub(super) fn option_set_by(name: &str, args: &[FlashArg]) -> Option<(OptionField, i32)> {
    let field = match name {
        "setInfiniteRange" => OptionField::InfiniteRange,
        "setEnemyMagnet" => OptionField::EnemyMagnet,
        "setLagKiller" => OptionField::LagKiller,
        "setHidePlayers" => OptionField::HidePlayers,
        "setDisableAnimations" => OptionField::DisableAnimations,
        "setSkipCutscenes" => OptionField::SkipCutscenes,
        "setWalkSpeed" => OptionField::WalkSpeed,
        _ => return None,
    };
    // (Without an argument the host SWF turns a switch on, and walks at 8.)
    let wanted = match args.first() {
        None => if field.is_number() { NORMAL_WALK_SPEED } else { 1 },
        Some(FlashArg::Bool(on)) => i32::from(*on),
        Some(FlashArg::Number(n)) if field.is_number() => (*n as i32).clamp(1, 99),
        Some(FlashArg::Number(n)) => i32::from(*n != 0.0),
        Some(FlashArg::String(s)) if field.is_number() => s.trim().parse::<i32>().unwrap_or(NORMAL_WALK_SPEED).clamp(1, 99),
        Some(FlashArg::String(s)) => i32::from(s.trim().eq_ignore_ascii_case("true") || s.trim() == "1"),
        Some(_) => 0,
    };
    Some((field, wanted))
}

/// Keeps what a script helper's or plugin's direct game call wanted as the tab's own while a
/// hold shows over it (`GuardedHost` sends the held value instead).
pub fn note_option_call(options: &OptionsStore, name: &str, args: &[FlashArg]) {
    match option_set_by(name, args) {
        Some((OptionField::WalkSpeed, speed)) => {
            options.note_call(OptionField::WalkSpeed, speed);
            options.note_call(OptionField::WalkSpeedEnabled, i32::from(speed != NORMAL_WALK_SPEED));
        }
        Some((field, wanted)) => options.note_call(field, wanted),
        None => {}
    }
}

/// The arguments to send instead when a game call sets an option an AI agent holds: a script
/// helper or plugin calling the game directly does not get around `options.hold`.
fn held_args(options: &OptionsStore, name: &str, args: &[FlashArg]) -> Option<Vec<FlashArg>> {
    let (field, wanted) = option_set_by(name, args)?;
    let value = match field {
        OptionField::WalkSpeed => options.held_walk_speed(wanted)?,
        _ => options.held_for_call(field, wanted)?,
    };
    Some(vec![if field.is_number() { FlashArg::from(value) } else { FlashArg::Bool(value != 0) }])
}

/// The tab's Flash host with the guard in front.
pub struct GuardedHost {
    inner: Arc<dyn FlashHost>,
    logs: Arc<LogBuffer>,
    options: Arc<OptionsStore>,
}

impl GuardedHost {
    pub fn new(inner: Arc<dyn FlashHost>, logs: Arc<LogBuffer>, options: Arc<OptionsStore>) -> Self {
        Self { inner, logs, options }
    }
}

impl FlashHost for GuardedHost {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        if let Err(why) = check_flash_call(name, args).and_then(|()| super::bridge::check(name, args)) {
            report_refusal(&self.logs, &why);
            return Err(BotError::FlashCall(name.to_string(), why));
        }
        let held = held_args(&self.options, name, args);
        let args = held.as_deref().unwrap_or(args);
        self.inner.call(name, args).map(|reply| super::bridge::filter_reply(name, reply))
    }
}

/// Writes a refusal to the tab's Debug log and the app log.
pub fn report_refusal(logs: &LogBuffer, why: &str) {
    let text = why.strip_prefix(BLOCKED_PREFIX).unwrap_or(why);
    logs.push_debug(format!("[Guard] {text}"));
    tracing::warn!("[Guard] {text}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flash_calls_naming_a_blocked_shop_are_refused() {
        assert!(check_flash_call("loadShop", &[FlashArg::Number(399.0)]).is_err());
        assert!(check_flash_call("loadShop", &[FlashArg::from("399")]).is_err());
        assert!(check_flash_call("buyItem", &[FlashArg::from(399), FlashArg::from("x")]).is_err());
        assert!(
            check_flash_call(
                "callGameFunction",
                &[FlashArg::from("world.sendLoadShopRequest"), FlashArg::from(399)]
            )
            .is_err()
        );
        let err = check_flash_call("loadShop", &[FlashArg::from(399)]).unwrap_err();
        assert!(err.starts_with(BLOCKED_PREFIX) && err.contains("399"), "{err}");
        assert!(check_flash_call("loadShop", &[FlashArg::from(398)]).is_ok());
        assert!(check_flash_call("loadQuest", &[FlashArg::from(399)]).is_ok());
        assert!(
            check_flash_call(
                "callGameFunction",
                &[FlashArg::from("world.sendLoadHairShopRequest"), FlashArg::from(5)]
            )
            .is_ok()
        );
    }

    /// Audit finding 1: AS3 `int()` wraps modulo 2^32, drops fractions and reads hex and
    /// exponents, so every one of these opens shop 399 in the game.
    #[test]
    fn shop_numbers_the_game_would_coerce_to_a_blocked_shop_are_refused() {
        let disguised = [
            FlashArg::Number(4_294_967_695.0),
            FlashArg::Number(399.5),
            FlashArg::Number(-4_294_966_897.0),
            FlashArg::from("399.0"),
            FlashArg::from("0x18F"),
            FlashArg::from("3.99e2"),
            FlashArg::from(" 399 "),
            FlashArg::from("+399"),
            FlashArg::from("0399"),
            FlashArg::Json(serde_json::json!(4_294_967_695_u64)),
            FlashArg::Json(serde_json::json!("0x18f")),
        ];
        for arg in &disguised {
            for name in ["loadShop", "buyItem"] {
                let mut args = vec![arg.clone()];
                if name == "buyItem" {
                    args.push(FlashArg::from("Sword"));
                }
                let err = check_flash_call(name, &args).expect_err(&format!("{name} {arg:?}"));
                assert!(err.starts_with(BLOCKED_PREFIX), "{err}");
            }
            assert!(
                check_flash_call("callGameFunction", &[FlashArg::from("world.sendLoadShopRequest"), arg.clone()])
                    .is_err(),
                "callGameFunction {arg:?}"
            );
        }
        // Any shop or trade number that is not a plain in-range integer is refused, 399 or not.
        for bad in [FlashArg::Number(5.5), FlashArg::from("5.0"), FlashArg::from("0x5"), FlashArg::Number(1e12), FlashArg::Null, FlashArg::Bool(true)] {
            assert!(check_flash_call("loadShop", std::slice::from_ref(&bad)).is_err(), "loadShop {bad:?}");
            assert!(check_flash_call("buyItemQty", &[FlashArg::from("x"), bad.clone()]).is_err(), "buyItemQty {bad:?}");
            assert!(
                check_flash_call("buyItemQtyById", &[FlashArg::from(1), bad.clone(), FlashArg::from(2)]).is_err(),
                "buyItemQtyById {bad:?}"
            );
        }
        assert!(check_flash_call("loadShop", &[]).is_err());
        // Plain numbers still work.
        assert!(check_flash_call("loadShop", &[FlashArg::from(5)]).is_ok());
        assert!(check_flash_call("loadShop", &[FlashArg::from("5")]).is_ok());
        assert!(check_flash_call("buyItem", &[FlashArg::Number(5.0), FlashArg::from("Sword")]).is_ok());
        assert!(check_flash_call("buyItemQty", &[FlashArg::from("Sword"), FlashArg::from(3)]).is_ok());
        assert!(check_flash_call("buyItemQtyById", &[FlashArg::from(1), FlashArg::from(2), FlashArg::from(3)]).is_ok());
        assert!(
            check_flash_call("callGameFunction", &[FlashArg::from("world.sendLoadShopRequest"), FlashArg::from("x")])
                .is_ok()
        );
    }

    #[test]
    fn packets_naming_a_blocked_shop_in_another_spelling_are_refused() {
        assert!(check_packet(b"%xt%zm%loadShop%1%4294967695%").is_err());
        assert!(check_packet(b"%xt%zm%loadShop%1%+399%").is_err());
        assert!(check_packet(b"%xt%zm%loadShop%1%0399%").is_err());
        assert!(check_packet(b"%xt%zm%loadShop%1%399.0%").is_err());
        assert!(check_packet(br#"{"t":"xt","b":{"o":{"cmd":"loadShop","shopId":4294967695}}}"#).is_err());
        assert!(check_packet(b"%xt%zm%loadShop%1%400%").is_ok());
    }

    #[test]
    fn a_blocked_shop_hidden_by_escapes_or_line_breaks_is_refused() {
        for hidden in [
            r#"{"cmd":"\u006coadShop","shopId":399}"#,
            r#"{"cmd":"loadShop","shopId":"\u0033\u00399"}"#,
            r#"{"cmd":"\u006coadShop","cmd":"x","shopId":399}"#,
            r#"{"cmd":"\u006coadShop","shopId":399"#,
            "{\"cmd\":\"loadShop\",\n\"shopId\":399}",
            "<m c='&#108;oadShop' s='&#x33;99'/>",
            "<m c='loadShop' x='\n%' s='399'/>",
            "%\n<m c='loadShop' x='\n%' s='399'/>",
            "&#37;<m c='loadShop' x='%' s='399'/>",
            "{\"cmd\":\"loadShop\",\"x\":\"\n%\",\"shopId\":399}",
        ] {
            assert!(check_packet(hidden.as_bytes()).is_err(), "{hidden}");
        }
        for fine in [
            r#"{"cmd":"\u006coadShop","shopId":400}"#,
            r#"{"cmd":"say","text":"\u00e9 399 \\ \u12"}"#,
            "%xt%zm%loadShop%1%400%\n%xt%zm%getDrop%399%399%",
            "\\",
            "&#",
        ] {
            assert!(check_packet(fine.as_bytes()).is_ok(), "{fine}");
        }
    }

    #[test]
    fn the_names_in_a_packet_are_read_the_same_way_in_every_shape() {
        for packet in ["%xt%zm%buyItem%1%2%3%", r#"{"cmd":"buy\u0049tem"}"#, "{\"cmd\":\n\"buyItem\"}", "x\0%xt%zm%buyItem%", "%\n<m x='\n%' c='buyItem'/>"] {
            assert!(packet_words(packet).iter().any(|w| w == "buyitem"), "{packet}");
        }
        assert!(!packet_words("%xt%zm%message%1%do not buyItem%").iter().any(|w| w == "buyitem"));
    }

    #[test]
    fn packets_opening_a_blocked_shop_are_refused() {
        assert!(check_packet(b"%xt%zm%loadShop%24387%399%").is_err());
        assert!(check_packet(b"%xt%zm%LOADSHOP%1%399%\0").is_err());
        assert!(check_packet(b"%xt%zm%loadShop%399%").is_err());
        assert!(check_packet(b"%xt%zm%buyItem%24387%5000%399%12%").is_err());
        assert!(check_packet(br#"{"t":"xt","b":{"o":{"cmd":"loadShop","shopId":399}}}"#).is_err());
        // A room numbered 399 is not a shop.
        assert!(check_packet(b"%xt%zm%loadShop%399%5%").is_ok());
        assert!(check_packet(b"%xt%zm%loadShop%24387%400%").is_ok());
        assert!(check_packet(b"%xt%zm%moveToCell%399%Enter%Spawn%").is_ok());
        assert!(check_packet(b"%xt%zm%getDrop%399%399%").is_ok());
    }

    #[test]
    fn unicode_digits_and_join_delimiters_are_blocked() {
        assert!(check_packet("%xt%zm%loadShop%1%٣٩٩%".as_bytes()).is_err());
        assert!(check_packet("%xt%zm%loadShop%1%３９９%".as_bytes()).is_err());
        assert!(check_packet(r#"{"t":"xt","b":{"o":{"cmd":"loadShop","shopId":３９９}}}"#.as_bytes()).is_err());
        assert!(check_flash_call("joinMap", &[FlashArg::from("battleon%extra")]).is_err());
        assert!(check_flash_call("moveToCell", &[FlashArg::from("Enter\0evil"), FlashArg::from("Spawn")]).is_err());
        assert!(check_flash_call("joinMap", &[FlashArg::from("battleon-1")]).is_ok());
    }
}
