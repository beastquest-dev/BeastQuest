//! BeastQuest: what a window shows that no picture of the whole window may carry.
//!
//! A picture of the whole app window (the control server's `screenshot`) holds whatever the
//! windows show. While a window shows a secret or a detail of the route (a password, the phone
//! pairing code, a token or webhook address in the clear, the proxy's address), that picture
//! is refused. A window says so in the same frame it shows the thing:
//!
//! ```ignore
//! if self.code_shown {
//!     grimlite_egui::screen_secrets::mark(ui.ctx(), ScreenSecret::PairingCode);
//! }
//! ```
//!
//! and the app reads [`shown`] after the frame's pass. A mark lasts for the pass it was made
//! in only, so a window that stops showing the thing stops refusing with no extra call.
//! (Windows that already report a secret their own way, the Accounts window's shown password
//! and the Proxy window, are read by the app directly.) A picture of one tab's game alone never
//! holds a window, so it is not refused for these. A test here fails for any source with a text
//! field that can be shown unmasked, or that shows the pairing code, and never marks.

use crate::system::this_computer;
use egui::{Context, Id};

/// A thing on screen that refuses a picture of the whole window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScreenSecret {
    /// A saved or typed password is shown (the Accounts window's Show).
    Password,
    /// The phone remote's pairing code is shown.
    PairingCode,
    /// A bot token or a webhook address is shown unmasked.
    Token,
    /// The Proxy window is open: it shows the proxy's host and port and this Mac's addresses.
    ProxyWindow,
    /// The game-blocked notice is up: it shows the proxy and this Mac's addresses.
    BlockedNotice,
    /// The Packet Log or the Logs window shows rows: messages in them are not cut.
    MessageRows,
}

impl ScreenSecret {
    pub const ALL: [ScreenSecret; 6] = [
        ScreenSecret::Password,
        ScreenSecret::PairingCode,
        ScreenSecret::Token,
        ScreenSecret::ProxyWindow,
        ScreenSecret::BlockedNotice,
        ScreenSecret::MessageRows,
    ];

    /// Why a picture of the window was refused, in plain words, one line.
    pub fn reason(self) -> &'static str {
        match self {
            ScreenSecret::Password => {
                "a saved password is shown in the Accounts window; hide it and try again"
            }
            ScreenSecret::PairingCode => {
                "the phone pairing code is on screen; finish or cancel pairing and try again"
            }
            ScreenSecret::Token => {
                "a token or webhook address is shown unmasked; hide it and try again"
            }
            ScreenSecret::ProxyWindow => {
                "the Proxy window is open and shows your proxy's address; close it and try again"
            }
            ScreenSecret::BlockedNotice => {
                this_computer!("the game is blocked and the notice on screen shows your proxy and ", "'s addresses")
            }
            ScreenSecret::MessageRows => {
                "the Packet Log or Logs window shows full messages; close it and try again"
            }
        }
    }
}

/// The marks of one pass.
#[derive(Clone, Default)]
struct Marks {
    pass: u64,
    shown: Vec<ScreenSecret>,
}

fn key() -> Id {
    Id::new("beastquest_screen_secrets")
}

/// Records that `secret` is on screen in the pass being drawn. Call it every pass it shows.
pub fn mark(ctx: &Context, secret: ScreenSecret) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|data| {
        let marks = data.get_temp_mut_or_default::<Marks>(key());
        if marks.pass != pass {
            *marks = Marks {
                pass,
                shown: Vec::new(),
            };
        }
        if !marks.shown.contains(&secret) {
            marks.shown.push(secret);
        }
    });
}

/// What was marked in the pass being drawn (read it after the windows were shown, in the same
/// pass). Marks of an earlier pass are not returned.
pub fn shown(ctx: &Context) -> Vec<ScreenSecret> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|data| {
        data.get_temp::<Marks>(key())
            .filter(|marks| marks.pass == pass)
            .map(|marks| marks.shown)
            .unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass(ctx: &Context, mut body: impl FnMut(&Context)) -> Vec<ScreenSecret> {
        let mut seen = Vec::new();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            body(ui.ctx());
            seen = shown(ui.ctx());
        }).textures_delta.clear();
        seen
    }

    #[test]
    fn a_mark_holds_for_its_own_pass_only() {
        let ctx = Context::default();
        let seen = pass(&ctx, |ctx| {
            mark(ctx, ScreenSecret::PairingCode);
            mark(ctx, ScreenSecret::PairingCode);
            mark(ctx, ScreenSecret::Token);
        });
        assert_eq!(seen, vec![ScreenSecret::PairingCode, ScreenSecret::Token]);
        // The window stopped showing the code: the next pass refuses nothing.
        assert!(pass(&ctx, |_| {}).is_empty());
        assert!(
            shown(&ctx).is_empty(),
            "read outside a pass, an old mark is not returned"
        );
    }

    /// Sources that can show a secret and report it another way than a mark, with how.
    const REPORT_OTHERWISE: &[(&str, &str)] = &[(
        "tools/accounts.rs",
        "the Accounts window reports a shown password through GrimliteUi::is_showing_secret",
    )];

    /// What in a source means it can show a secret: a text field that can be shown unmasked,
    /// or the phone pairing code (matched without case).
    const SHOWS_A_SECRET: &[&str] = &[".password(", "pairing code", "pairing_code", "pair_code"];

    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read the source folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// A window that can show a secret marks it while it does. No window of this kind marks
    /// today (the phone pairing code and token and the alerts' webhook field come with their
    /// own windows), so this holds the rule for them: a source with a field that can be shown
    /// unmasked, or that shows the pairing code, uses `mark`, or is listed in
    /// `REPORT_OTHERWISE` with how it reports.
    #[test]
    fn every_window_that_can_show_a_secret_marks_it() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        assert!(files.len() > 10, "the sources were found: {}", files.len());
        let mut missing = Vec::new();
        for path in files {
            let rel = path
                .strip_prefix(&root)
                .expect("under src")
                .to_string_lossy()
                .replace('\\', "/");
            if rel == "screen_secrets.rs" || REPORT_OTHERWISE.iter().any(|(file, _)| *file == rel)
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read a source");
            let lower = text.to_ascii_lowercase();
            let shows = SHOWS_A_SECRET.iter().any(|p| lower.contains(&p.to_ascii_lowercase()));
            let marks = text.contains("screen_secrets") && text.contains("mark(");
            if shows && !marks {
                missing.push(rel);
            }
        }
        assert!(
            missing.is_empty(),
            "these can show a secret but never call screen_secrets::mark (or say in REPORT_OTHERWISE how they report): {missing:?}"
        );
        for (file, _) in REPORT_OTHERWISE {
            assert!(root.join(file).exists(), "{file} is gone: drop it from REPORT_OTHERWISE");
        }
    }

    #[test]
    fn every_reason_is_one_plain_line() {
        for secret in ScreenSecret::ALL {
            let reason = secret.reason();
            assert!(
                !reason.is_empty() && !reason.contains('\n') && reason.len() < 120,
                "{reason}"
            );
            assert!(
                !reason.contains('\u{2014}') && !reason.contains('\u{2013}'),
                "no dashes: {reason}"
            );
            let lower = reason.to_ascii_lowercase();
            assert!(
                !lower.contains("grimoire") && !lower.contains("grimlite"),
                "{reason}"
            );
        }
    }
}
