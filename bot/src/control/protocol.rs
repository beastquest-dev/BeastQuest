//! Wire constants, error codes and frame builders of the control protocol
//! (`docs/CONTROL-PROTOCOL.md`).

use serde_json::{Value, json};
use std::fmt;

pub const PROTOCOL_VERSION: i64 = 1;
/// Longest frame a client may send.
pub const MAX_CLIENT_FRAME: usize = 1024 * 1024;
/// Longest frame the server sends (a screenshot is the largest).
pub const MAX_SERVER_FRAME: usize = 16 * 1024 * 1024;
/// Requests one connection may have running at once.
pub const MAX_IN_FLIGHT: usize = 8;
/// Timeout for a request whose command names none.
pub const DEFAULT_TIMEOUT_MS: u64 = 15_000;
/// Longest timeout a request may ask for.
pub const MAX_TIMEOUT_MS: u64 = 3_600_000;
/// How long a new connection has to send `hello`.
pub const HELLO_TIMEOUT_MS: u64 = 5_000;

/// The stable error codes of section 4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    BadFrame,
    BadRequest,
    UnknownCommand,
    Unsupported,
    Forbidden,
    Blocked,
    NeedsApproval,
    NoTab,
    NoGame,
    NotLoggedIn,
    NotFound,
    Refused,
    Busy,
    Timeout,
    Cancelled,
    Stopped,
    GameError,
    AppUnavailable,
    Internal,
}

impl ErrorCode {
    pub const ALL: [ErrorCode; 19] = [
        ErrorCode::BadFrame,
        ErrorCode::BadRequest,
        ErrorCode::UnknownCommand,
        ErrorCode::Unsupported,
        ErrorCode::Forbidden,
        ErrorCode::Blocked,
        ErrorCode::NeedsApproval,
        ErrorCode::NoTab,
        ErrorCode::NoGame,
        ErrorCode::NotLoggedIn,
        ErrorCode::NotFound,
        ErrorCode::Refused,
        ErrorCode::Busy,
        ErrorCode::Timeout,
        ErrorCode::Cancelled,
        ErrorCode::Stopped,
        ErrorCode::GameError,
        ErrorCode::AppUnavailable,
        ErrorCode::Internal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::BadFrame => "bad_frame",
            ErrorCode::BadRequest => "bad_request",
            ErrorCode::UnknownCommand => "unknown_command",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::Forbidden => "forbidden",
            ErrorCode::Blocked => "blocked",
            ErrorCode::NeedsApproval => "needs_approval",
            ErrorCode::NoTab => "no_tab",
            ErrorCode::NoGame => "no_game",
            ErrorCode::NotLoggedIn => "not_logged_in",
            ErrorCode::NotFound => "not_found",
            ErrorCode::Refused => "refused",
            ErrorCode::Busy => "busy",
            ErrorCode::Timeout => "timeout",
            ErrorCode::Cancelled => "cancelled",
            ErrorCode::Stopped => "stopped",
            ErrorCode::GameError => "game_error",
            ErrorCode::AppUnavailable => "app_unavailable",
            ErrorCode::Internal => "internal",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        ErrorCode::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

/// A command's failure, as sent in a `res` frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlError {
    pub code: ErrorCode,
    pub message: String,
}

impl ControlError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BadRequest, message)
    }

    pub fn to_json(&self) -> Value {
        json!({"code": self.code.as_str(), "message": self.message})
    }
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for ControlError {}

impl From<crate::host::BotError> for ControlError {
    fn from(e: crate::host::BotError) -> Self {
        match e {
            crate::host::BotError::NoHost => {
                ControlError::new(ErrorCode::NoGame, "the game is not loaded in this tab")
            }
            crate::host::BotError::Stopped => ControlError::new(ErrorCode::Stopped, "stopped"),
            crate::host::BotError::FlashCall(name, why) => {
                if why.starts_with(crate::control::guard::BLOCKED_PREFIX) {
                    ControlError::new(ErrorCode::Blocked, why)
                } else {
                    ControlError::new(ErrorCode::GameError, format!("game call {name} failed: {why}"))
                }
            }
        }
    }
}

pub fn res_ok(id: i64, value: Value) -> Value {
    json!({"t": "res", "id": id, "ok": true, "value": value})
}

pub fn res_err(id: i64, err: &ControlError) -> Value {
    json!({"t": "res", "id": id, "ok": false, "error": err.to_json()})
}

pub fn bye(code: &str, message: &str) -> Value {
    json!({"t": "bye", "code": code, "message": message})
}

/// Parameters of one request, with the names already read so unknown ones can be refused.
pub struct Params<'a> {
    map: Option<&'a serde_json::Map<String, Value>>,
}

impl<'a> Params<'a> {
    pub fn new(params: &'a Value) -> Result<Self, ControlError> {
        match params {
            Value::Null => Ok(Self { map: None }),
            Value::Object(map) => Ok(Self { map: Some(map) }),
            _ => Err(ControlError::bad_request("params must be a JSON object")),
        }
    }

    /// Refuses any parameter name not in `known`.
    pub fn only(&self, known: &[&str]) -> Result<(), ControlError> {
        if let Some(map) = self.map
            && let Some(extra) = map.keys().find(|k| !known.contains(&k.as_str()))
        {
            return Err(ControlError::bad_request(format!(
                "unknown parameter `{extra}` (this command takes: {})",
                if known.is_empty() { "none".to_string() } else { known.join(", ") }
            )));
        }
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&'a Value> {
        self.map.and_then(|m| m.get(name)).filter(|v| !v.is_null())
    }

    pub fn opt_str(&self, name: &str) -> Result<Option<String>, ControlError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(ControlError::bad_request(format!("`{name}` must be a string"))),
        }
    }

    pub fn str(&self, name: &str) -> Result<String, ControlError> {
        let s = self
            .opt_str(name)?
            .ok_or_else(|| ControlError::bad_request(format!("`{name}` is required")))?;
        if s.trim().is_empty() {
            return Err(ControlError::bad_request(format!("`{name}` must not be empty")));
        }
        Ok(s)
    }

    pub fn opt_i64(&self, name: &str) -> Result<Option<i64>, ControlError> {
        match self.get(name) {
            None => Ok(None),
            Some(v) => v
                .as_i64()
                .or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
                .map(Some)
                .ok_or_else(|| ControlError::bad_request(format!("`{name}` must be an integer"))),
        }
    }

    pub fn i64(&self, name: &str) -> Result<i64, ControlError> {
        self.opt_i64(name)?
            .ok_or_else(|| ControlError::bad_request(format!("`{name}` is required")))
    }

    pub fn i32(&self, name: &str) -> Result<i32, ControlError> {
        i32::try_from(self.i64(name)?)
            .map_err(|_| ControlError::bad_request(format!("`{name}` is out of range")))
    }

    pub fn opt_i32(&self, name: &str) -> Result<Option<i32>, ControlError> {
        self.opt_i64(name)?
            .map(|n| {
                i32::try_from(n)
                    .map_err(|_| ControlError::bad_request(format!("`{name}` is out of range")))
            })
            .transpose()
    }

    pub fn opt_bool(&self, name: &str) -> Result<Option<bool>, ControlError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(ControlError::bad_request(format!("`{name}` must be true or false"))),
        }
    }

    pub fn bool_or(&self, name: &str, default: bool) -> Result<bool, ControlError> {
        Ok(self.opt_bool(name)?.unwrap_or(default))
    }

    pub fn opt_str_list(&self, name: &str) -> Result<Option<Vec<String>>, ControlError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| {
                    v.as_str().map(str::to_string).ok_or_else(|| {
                        ControlError::bad_request(format!("`{name}` must be a list of strings"))
                    })
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Some),
            Some(_) => Err(ControlError::bad_request(format!("`{name}` must be a list of strings"))),
        }
    }

    pub fn opt_i64_list(&self, name: &str) -> Result<Option<Vec<i64>>, ControlError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| {
                    v.as_i64().ok_or_else(|| {
                        ControlError::bad_request(format!("`{name}` must be a list of integers"))
                    })
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Some),
            Some(_) => {
                Err(ControlError::bad_request(format!("`{name}` must be a list of integers")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_round_trip() {
        for code in ErrorCode::ALL {
            assert_eq!(ErrorCode::parse(code.as_str()), Some(code));
        }
    }

    #[test]
    fn params_refuse_unknown_names_and_wrong_types() {
        let v = json!({"monster": "Frogzard", "qty": 3, "oops": 1});
        let p = Params::new(&v).unwrap();
        assert_eq!(p.only(&["monster", "qty"]).unwrap_err().code, ErrorCode::BadRequest);
        assert_eq!(p.str("monster").unwrap(), "Frogzard");
        assert_eq!(p.i32("qty").unwrap(), 3);
        assert!(p.str("qty").is_err());
        assert!(Params::new(&json!([1])).is_err());
        assert!(Params::new(&Value::Null).unwrap().only(&[]).is_ok());
    }
}

/// Standard base64 with padding (screenshots travel as text in JSON).
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}

/// The reverse of `base64_encode`. `None` on any character outside the alphabet.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let bytes: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for quad in bytes.chunks(4) {
        let pad = quad.iter().rev().take_while(|b| **b == b'=').count();
        if pad > 2 {
            return None;
        }
        let mut n = 0u32;
        for (i, c) in quad.iter().enumerate() {
            let v = if i >= 4 - pad { 0 } else { val(*c)? };
            n = (n << 6) | v;
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod base64_tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for s in ["", "f", "fo", "foo", "foob", "fooba", "foobar"] {
            let e = base64_encode(s.as_bytes());
            assert_eq!(base64_decode(&e).unwrap(), s.as_bytes(), "{s}");
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert!(base64_decode("Zm9v!").is_none());
    }
}
