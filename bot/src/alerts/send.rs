//! One request to Discord, and what its answer means. Errors are put in our own words: the
//! network library's own text can hold the address.

use std::io::Read;
use std::time::Duration;

use reqwest::Url;
use reqwest::blocking::{Client, Response};
use reqwest::header::{CONTENT_TYPE, HeaderMap, RETRY_AFTER};
use serde_json::Value;

use super::address::{Webhook, is_id};

/// How long to wait when Discord says "too many" without saying how long.
const UNSTATED_WAIT: Duration = Duration::from_secs(60);
/// A longer wait than this only means the number was nonsense.
const LONGEST_WAIT: f64 = 7.0 * 24.0 * 3600.0;
const ANSWER_MAX: u64 = 64 * 1024;
/// Discord's code for a message that is gone, while the webhook still works.
const UNKNOWN_MESSAGE: i64 = 10008;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    New,
    Edit(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Outcome {
    /// `rest`: Discord's own count says to wait this long before the next one.
    Sent { id: Option<String>, rest: Option<Duration> },
    /// Too many requests: nothing may be sent before this has passed.
    Limited(Duration),
    /// The webhook was deleted or its address no longer works.
    Gone,
    /// The message to edit was deleted.
    MessageGone,
    /// It did not arrive; trying again is safe.
    Retry(String),
    /// It may or may not have arrived.
    Unsure,
    /// Discord said no, and would again.
    Refused(u16),
}

/// The way out: `None` is a direct connection, which only a run without a proxy may use. `Err`
/// means nothing may be sent now.
pub(super) type Route = Box<dyn Fn() -> Result<Option<Url>, String> + Send + Sync>;

/// The privacy gate's route, asked again for every message.
pub(super) fn gate_route() -> Result<Option<Url>, String> {
    let gate = crate::privacy::gate_if_started().ok_or("the connection check has not started")?;
    let no_proxy =
        matches!(crate::privacy::saved_proxy(), crate::privacy::SavedProxy::Off) && crate::privacy::outside_proxy_allowed();
    route_for(gate.phase(), no_proxy, gate.client_proxy())
}

/// Direct (`None`) only when no proxy is saved or in use. With one, its checked relay or nothing.
pub(super) fn route_for(phase: crate::privacy::Phase, no_proxy: bool, relay: Option<Url>) -> Result<Option<Url>, String> {
    use crate::privacy::Phase;
    match phase {
        Phase::Direct if no_proxy => Ok(None),
        Phase::Direct => Err("the proxy setting changed; restart BeastQuest".into()),
        Phase::Safe => relay.map(Some).ok_or_else(|| "the proxy is not ready".into()),
        Phase::Checking => Err("the proxy check is still running".into()),
        Phase::Blocked => Err("the proxy is down or did not pass its check".into()),
    }
}

pub(super) struct Discord {
    timeout: Duration,
    client: Option<(Option<Url>, Client)>,
    /// A local server that stands in for Discord. Only tests can set it.
    #[cfg(test)]
    pub(super) stand_in: Option<String>,
}

impl Discord {
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            client: None,
            #[cfg(test)]
            stand_in: None,
        }
    }

    fn client(&mut self, route: Option<Url>) -> Result<Client, String> {
        if let Some((made_for, client)) = &self.client
            && *made_for == route
        {
            return Ok(client.clone());
        }
        let builder = crate::privacy::check::client_builder(route.as_ref())
            .map_err(|_| "the proxy could not be used".to_string())?;
        #[cfg(test)]
        let builder = if route.is_none() { builder.no_proxy() } else { builder };
        let client = builder
            .timeout(self.timeout)
            .connect_timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .build()
            .map_err(|_| "the connection could not be set up".to_string())?;
        self.client = Some((route, client.clone()));
        Ok(client)
    }

    fn address(&self, hook: &Webhook) -> String {
        #[cfg(test)]
        {
            // A test that forgot its stand-in must never reach Discord.
            let base = self.stand_in.as_deref().expect("a test needs a stand-in server");
            format!("{base}{}", hook.secret_path())
        }
        #[cfg(not(test))]
        hook.secret_address()
    }

    pub fn send(&mut self, hook: &Webhook, route: Option<Url>, target: &Target, body: Vec<u8>) -> Outcome {
        let client = match self.client(route) {
            Ok(c) => c,
            Err(why) => return Outcome::Retry(why),
        };
        let address = self.address(hook);
        let request = match target {
            // `wait` makes Discord answer with the message, whose ID the later edits need.
            Target::New => client.post(format!("{address}?wait=true")),
            Target::Edit(id) => client.patch(format!("{address}/messages/{id}")),
        };
        match request.header(CONTENT_TYPE, "application/json").body(body).send() {
            Ok(answer) => read(answer, target),
            Err(e) if e.is_connect() => Outcome::Retry("Discord could not be reached".into()),
            Err(_) => Outcome::Unsure,
        }
    }
}

fn read(answer: Response, target: &Target) -> Outcome {
    let status = answer.status().as_u16();
    let headers = answer.headers().clone();
    let mut text = Vec::new();
    let _ = answer.take(ANSWER_MAX).read_to_end(&mut text);
    let json: Value = serde_json::from_slice(&text).unwrap_or(Value::Null);
    match status {
        200..=299 => {
            let id = json["id"].as_str().filter(|id| is_id(id)).map(str::to_owned);
            let used_up = header(&headers, "x-ratelimit-remaining") == Some(0.0);
            let rest = header(&headers, "x-ratelimit-reset-after").filter(|_| used_up).and_then(wait);
            Outcome::Sent { id, rest }
        }
        429 => {
            let said = [header(&headers, RETRY_AFTER.as_str()), json["retry_after"].as_f64()];
            // The longer of the two, when both are given.
            Outcome::Limited(said.into_iter().flatten().filter_map(wait).max().unwrap_or(UNSTATED_WAIT))
        }
        404 if matches!(target, Target::Edit(_)) && json["code"].as_i64() == Some(UNKNOWN_MESSAGE) => {
            Outcome::MessageGone
        }
        401 | 404 => Outcome::Gone,
        500..=599 => Outcome::Retry("Discord had a problem".into()),
        other => Outcome::Refused(other),
    }
}

fn header(headers: &HeaderMap, name: &str) -> Option<f64> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

fn wait(secs: f64) -> Option<Duration> {
    (secs.is_finite() && secs >= 0.0).then(|| Duration::from_secs_f64(secs.min(LONGEST_WAIT)))
}
