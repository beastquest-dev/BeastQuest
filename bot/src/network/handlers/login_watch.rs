//! What the game server says about the login itself: it let the player in, it refused, or it warns
//! that it will log the player out. The message is only read, never logged or kept: it can hold
//! the account name and a login token.
//!
//! Unconfirmed against a packet log: that a refusal is a `loginResponse` that is not `true` with
//! the text in one of its fields, and that the warning is named `logoutWarning`.

use crate::capture::{Interceptor, MessageInfo};
use serde_json::Value;

/// The name of the game's logout warning.
const LOGOUT_WARNING: &str = "logoutwarning";
const LOGIN_ANSWER: &str = "loginresponse";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginNews {
    Entered,
    /// The texts of the refusal, as the server sent them. For comparing; never for a log.
    Refused(Vec<String>),
    /// An answer with no clear yes or no, with its texts: news only when they tell of a ban.
    Unclear(Vec<String>),
    /// The game will log the player out, with its text when it sent one.
    LogoutWarning(Option<String>),
}

/// A sentence, not a name, a token or a number.
fn is_sentence(text: &str) -> bool {
    text.split_whitespace().count() >= 3
}

/// A clear yes or no.
fn yes_or_no(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => match n.as_i64() {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        },
        Value::String(s) if s == "0" || s.eq_ignore_ascii_case("false") => Some(false),
        Value::String(s) if s == "1" || s.eq_ignore_ascii_case("true") => Some(true),
        _ => None,
    }
}

/// Reads one server message.
pub fn read(message: &MessageInfo) -> Option<LoginNews> {
    let (name, accepted, texts) = if let Some(rest) = message.content.trim_start().strip_prefix("%xt%") {
        let mut fields = rest.split('%');
        let name = fields.next()?.to_ascii_lowercase();
        if name != LOGIN_ANSWER && name != LOGOUT_WARNING {
            return None;
        }
        let texts: Vec<String> = fields.skip(1).map(str::to_string).collect();
        (name, texts.first().and_then(|t| yes_or_no(&Value::from(t.as_str()))), texts)
    } else {
        let lower = message.content.to_ascii_lowercase();
        if !lower.contains(LOGIN_ANSWER) && !lower.contains(LOGOUT_WARNING) {
            return None;
        }
        let answer = message.parsed_json()?.get("b")?.get("o")?.as_object()?;
        let name = answer.get("cmd")?.as_str()?.to_ascii_lowercase();
        // One no outweighs a yes.
        let accepted = ["bSuccess", "success"].iter().filter_map(|k| yes_or_no(answer.get(*k)?)).reduce(|a, b| a && b);
        let texts = answer.values().filter_map(Value::as_str).map(str::to_string).collect();
        (name, accepted, texts)
    };
    match name.as_str() {
        LOGIN_ANSWER => Some(match accepted {
            Some(true) => LoginNews::Entered,
            Some(false) => LoginNews::Refused(texts),
            None => LoginNews::Unclear(texts),
        }),
        LOGOUT_WARNING => Some(LoginNews::LogoutWarning(texts.into_iter().find(|t| is_sentence(t)))),
        _ => None,
    }
}

/// Hands the news to the tab.
pub struct LoginWatch<F>(pub F);

impl<F: Fn(LoginNews) + Send + Sync> Interceptor for LoginWatch<F> {
    fn intercept(&self, message: &mut MessageInfo, outbound: bool) {
        if !outbound && let Some(news) = read(message) {
            (self.0)(news);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn news(raw: &str) -> Option<LoginNews> {
        read(&MessageInfo::new(raw))
    }

    #[test]
    fn login_answers_and_the_logout_warning_are_told_apart() {
        assert_eq!(news("%xt%loginResponse%-1%true%42%Hero%"), Some(LoginNews::Entered));
        let Some(LoginNews::Refused(texts)) = news("%xt%loginResponse%-1%false%-1%Hero%Made up: this account is banned.%") else {
            panic!()
        };
        assert!(texts.iter().any(|t| t.contains("banned")));
        assert!(matches!(
            news(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loginResponse","bSuccess":0,"sMsg":"Made up: account disabled"}}}"#),
            Some(LoginNews::Refused(t)) if t.iter().any(|t| t.contains("disabled"))
        ));
        // A token, a name or a number is never taken for the warning's text.
        assert_eq!(news("%xt%logoutWarning%-1%MADEUPTOKEN%60%"), Some(LoginNews::LogoutWarning(None)));
        assert_eq!(
            news("%xt%logoutWarning%-1%You will be logged out%60%"),
            Some(LoginNews::LogoutWarning(Some("You will be logged out".into())))
        );
    }

    #[test]
    fn only_a_clear_yes_is_a_login() {
        for body in ["", r#","bSuccess":null"#, r#","success":"maybe""#, r#","bSuccess":7"#] {
            let raw = format!(r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"loginResponse"{body},"sMsg":"Made up"}}}}}}"#);
            assert!(matches!(news(&raw), Some(LoginNews::Unclear(t)) if t.iter().any(|t| t == "Made up")), "{raw}");
        }
        assert!(matches!(news("%xt%loginResponse%-1%"), Some(LoginNews::Unclear(_))));
        for body in ["\"bSuccess\":1", "\"success\":true", "\"bSuccess\":\"1\""] {
            let raw = format!(r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"loginResponse",{body}}}}}}}"#);
            assert_eq!(news(&raw), Some(LoginNews::Entered), "{raw}");
        }
        let both = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loginResponse","bSuccess":1,"success":false}}}"#;
        assert!(matches!(news(both), Some(LoginNews::Refused(_))));
    }

    #[test]
    fn chat_and_other_messages_are_never_login_news() {
        for raw in [
            "%xt%chatm%0%zone~loginResponse false banned%Someone%",
            "%xt%server%-1%logoutWarning you are banned%",
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"chatm","msg":"loginResponse: banned"}}}"#,
            "",
        ] {
            assert_eq!(news(raw), None, "{raw}");
        }
    }
}
