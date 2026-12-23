//! The webhook address the owner pasted. It works like a password: anyone who has it can post in
//! the channel. So the type has no way to be printed, and what it refuses is never repeated.

use std::fmt;

/// The only hosts a message may go to.
const HOSTS: [&str; 2] = ["discord.com", "discordapp.com"];
const PATH: &str = "/api/webhooks/";

pub const NOT_A_WEBHOOK: &str =
    "That isn't a Discord webhook address. In Discord, open the channel's settings, then Integrations, \
     then Webhooks, and use Copy Webhook URL.";

#[derive(Clone, PartialEq, Eq)]
pub struct Webhook {
    host: &'static str,
    id: String,
    token: String,
}

impl fmt::Debug for Webhook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Webhook(hidden)")
    }
}

impl Webhook {
    /// Which webhook it is, whatever the host is written as. Not to be shown.
    pub(super) fn id(&self) -> &str {
        &self.id
    }

    /// Accepts `https://<Discord host>/api/webhooks/<id>/<token>` and nothing else. The text is
    /// compared as written, not run through a URL parser, so no spelling a parser would tidy up
    /// (a sign-in part, a port, `..`, a backslash) can point somewhere else.
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        let rest = raw.trim().strip_prefix("https://").ok_or(NOT_A_WEBHOOK)?;
        let (host, rest) = HOSTS
            .into_iter()
            .find_map(|h| Some((h, rest.strip_prefix(h)?.strip_prefix(PATH)?)))
            .ok_or(NOT_A_WEBHOOK)?;
        let (id, token) = rest.split_once('/').ok_or(NOT_A_WEBHOOK)?;
        let token_ok = (50..=120).contains(&token.len())
            && token.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if !is_id(id) || !token_ok {
            return Err(NOT_A_WEBHOOK);
        }
        Ok(Self { host, id: id.into(), token: token.into() })
    }

    /// What a window may show.
    pub fn masked(&self) -> String {
        format!("{}{PATH}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}", self.host)
    }

    /// The whole address, for the Keychain and the request itself. Never for a log, an error, a
    /// file or a window.
    pub fn secret_address(&self) -> String {
        format!("https://{}{}", self.host, self.secret_path())
    }

    pub(super) fn secret_path(&self) -> String {
        format!("{PATH}{}/{}", self.id, self.token)
    }
}

/// A Discord ID: digits only. Message IDs come from the server's answer and go into the next
/// address, so they are checked too.
pub(super) fn is_id(s: &str) -> bool {
    (15..=25).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}
