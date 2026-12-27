//! The BeastQuest Discord server: its invites, and the text of a script request. Nothing here
//! sends anything: the app copies the text and opens an invite, and the user does the rest.

use reqwest::Url;

use super::text::cut_webhooks;
use crate::engine::run_record::Scrubber;

/// The invite behind "Join our Discord". It never expires. Were it empty, the
/// button would be hidden.
const INVITE: &str = "https://discord.gg/N6TGezgRjZ";
/// The invite to the requests channel, behind "Request a script". It never expires.
const REQUESTS_INVITE: &str = "https://discord.gg/g3WsvmfFfF";

const NAME_MAX: usize = 80;
const WHAT_MAX: usize = 1200;
const LINK_MAX: usize = 300;

pub fn invite() -> Option<&'static str> {
    is_invite(INVITE).then_some(INVITE)
}

pub fn requests_invite() -> Option<&'static str> {
    is_invite(REQUESTS_INVITE).then_some(REQUESTS_INVITE)
}

/// Only an official invite address is ever opened.
pub(super) fn is_invite(address: &str) -> bool {
    // Compared part by part: a comparison with a whole address leaves a cut-off piece of it in the
    // Linux program ("https://discord."), which the release check rightly refuses.
    let mut parts = address.split('/');
    let mut next = || parts.next().unwrap_or_default();
    let secure = next() == "https:" && next().is_empty();
    let known = match next() {
        "discord.gg" => true,
        "discord.com" => next() == "invite",
        _ => false,
    };
    let code = next();
    secure
        && known
        && parts.next().is_none()
        && (2..=64).contains(&code.len())
        && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// What someone typed in the "Request a script" window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptRequest {
    pub name: String,
    pub what: String,
    pub link: String,
}

impl ScriptRequest {
    /// The text to copy, or what is still wrong. `scrub` cuts the names, addresses and paths the
    /// app knows about, so none is posted by accident.
    pub fn text(&self, scrub: &Scrubber) -> Result<String, &'static str> {
        let name = line(scrub, &self.name, NAME_MAX);
        if name.is_empty() {
            return Err("Give the script a name.");
        }
        // Room for more than is allowed, so a line that is too long is refused and not cut.
        let what: Vec<String> =
            self.what.lines().map(|l| line(scrub, l, 2 * WHAT_MAX)).filter(|l| !l.is_empty()).collect();
        let what = what.join("\n");
        if what.is_empty() {
            return Err("Say what it should do.");
        }
        if what.chars().count() > WHAT_MAX {
            return Err("What it should do is too long. Keep it under 1200 characters.");
        }
        let mut out = format!("Script request: {name}\nWhat it should do: {what}");
        if !self.link.trim().is_empty() {
            // In angle brackets Discord shows no preview.
            out.push_str(&format!("\nLink: <{}>", web_link(self.link.trim())?));
        }
        Ok(out)
    }
}

/// One line without names, webhook addresses, hidden characters or a way to ping.
fn line(scrub: &Scrubber, text: &str, max: usize) -> String {
    let seen: String = cut_webhooks(text).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    scrub.clean(&seen, max).trim().replace('@', "@\u{200B}").replace("<#", "<\u{200B}#")
}

fn web_link(typed: &str) -> Result<String, &'static str> {
    const BAD: &str = "The link must be a full web address, with https:// at the start.";
    let url = Url::parse(typed).map_err(|_| BAD)?;
    let named = url.host_str().is_some_and(|h| h.contains('.') && h.parse::<std::net::Ipv4Addr>().is_err());
    if !matches!(url.scheme(), "https" | "http") || !named || !url.username().is_empty() || url.password().is_some() {
        return Err(BAD);
    }
    let shown = url.to_string();
    if shown.len() > LINK_MAX {
        return Err("The link is too long.");
    }
    if cut_webhooks(&shown) != shown {
        return Err("That is a webhook address, which is a secret. Leave it out.");
    }
    Ok(shown.replace('>', "%3E"))
}
