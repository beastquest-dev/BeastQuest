//! `ui.message_box` and `ui.input`: a script helper asks the owner something. The question waits
//! here, one per tab, until the Scripts window's run panel shows it and the owner answers, or it is
//! cancelled. A question is one of three kinds: the panel's fixed button sets, up to four buttons
//! the script named, or one line of typed text.
//!
//! The helper side (`ask`, `ask_labels`, `ask_input`) runs on a control worker; the window side
//! reads [`pending`] each frame and answers with [`answer`], [`answer_label`] or [`answer_text`].
//! Nothing here draws or focuses anything: the panel shows the text as plain text under its own
//! fixed label. A typed answer lives here only until the helper takes it; it is never logged and
//! [`InputAnswer`] hides it from `Debug`.

use super::protocol::{ControlError, ErrorCode};
use crate::Bot;
use parking_lot::{Condvar, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Weak};
use std::time::{Duration, Instant};

/// Longest text shown, in characters, after cleaning.
pub const MAX_TEXT_CHARS: usize = 1000;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
pub const MIN_TIMEOUT: Duration = Duration::from_secs(1);
pub const MAX_TIMEOUT: Duration = Duration::from_secs(300);
/// Most buttons a script may name, and the longest name, in characters, after cleaning.
pub const MAX_LABELS: usize = 4;
pub const MAX_LABEL_CHARS: usize = 32;
/// Longest typed answer: a number is at most nine digits (always fits an `int`), text 200 characters.
pub const MAX_NUMBER_DIGITS: usize = 9;
pub const MAX_INPUT_CHARS: usize = 200;
/// How often a waiting question looks at its stop flag and deadline.
const SLICE: Duration = Duration::from_millis(50);

/// The button sets a helper may ask for. The labels are the panel's, never the helper's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buttons {
    Ok,
    OkCancel,
    YesNo,
    YesNoCancel,
}

impl Buttons {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ok" => Some(Self::Ok),
            "ok_cancel" => Some(Self::OkCancel),
            "yes_no" => Some(Self::YesNo),
            "yes_no_cancel" => Some(Self::YesNoCancel),
            _ => None,
        }
    }

    /// The buttons the panel draws, in order.
    pub fn buttons(self) -> &'static [Button] {
        match self {
            Self::Ok => &[Button::Ok],
            Self::OkCancel => &[Button::Ok, Button::Cancel],
            Self::YesNo => &[Button::Yes, Button::No],
            Self::YesNoCancel => &[Button::Yes, Button::No, Button::Cancel],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Ok,
    Cancel,
    Yes,
    No,
}

impl Button {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Cancel => "cancel",
            Self::Yes => "yes",
            Self::No => "no",
        }
    }
}

/// What a text question asks for.
#[derive(Clone, PartialEq, Eq)]
pub struct InputSpec {
    /// Digits only, one to [`MAX_NUMBER_DIGITS`] of them.
    pub numeric: bool,
    /// What the field starts with (cleaned; digits only when `numeric`). May be empty.
    pub default: String,
}

// A script can ask again using the last answer as its default.
impl std::fmt::Debug for InputSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InputSpec").field("numeric", &self.numeric).finish_non_exhaustive()
    }
}

/// What the owner is asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One of the panel's fixed button sets; the names are the panel's.
    Buttons(Buttons),
    /// Buttons the script named: one to [`MAX_LABELS`], already cleaned (see [`clean_labels`]).
    /// Untrusted text. The panel adds its own Cancel when none of them says so.
    Labels(Vec<String>),
    /// One line of typed text.
    Input(InputSpec),
}

/// What the helper gets back from a button question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub button: Button,
    /// True only when the question ran out of time (the button is then `cancel`).
    pub timed_out: bool,
}

/// What the helper gets back from a custom-label question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LabelAnswer {
    /// The label clicked (its place in the list); `None` when the question ended any other way.
    pub index: Option<usize>,
    pub timed_out: bool,
}

/// What the helper gets back from a text question. The typed text is private: `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct InputAnswer {
    /// The text the owner typed and confirmed; `None` when the question ended any other way.
    pub text: Option<String>,
    pub timed_out: bool,
}

impl std::fmt::Debug for InputAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InputAnswer")
            .field("text", &self.text.as_ref().map(|_| "(hidden)"))
            .field("timed_out", &self.timed_out)
            .finish()
    }
}

/// A question as the panel sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    /// Pass back to [`answer`], so an answer meant for an older question is ignored.
    pub id: u64,
    /// Plain text, already cleaned (see [`clean_text`]). Untrusted: show it, never act on it.
    pub text: String,
    pub kind: Kind,
    pub deadline: Instant,
}

/// How the owner answered.
enum Reply {
    Button(Button),
    Label(usize),
    /// Already checked against the question's [`InputSpec`]. Never logged or printed.
    Text(String),
}

struct Open {
    bot: Weak<Bot>,
    question: Pending,
    answer: Option<Reply>,
}

static OPEN: LazyLock<(Mutex<Vec<Open>>, Condvar)> = LazyLock::new(|| (Mutex::new(Vec::new()), Condvar::new()));
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn same_bot(open: &Open, bot: &Bot) -> bool {
    std::ptr::eq(open.bot.as_ptr(), bot)
}

/// The text as the panel may show it: control characters other than line breaks and invisible
/// direction or zero-width marks removed, at most three line breaks in a row, at most
/// [`MAX_TEXT_CHARS`] characters (a longer text ends in "..."). Empty is refused.
pub fn clean_text(text: &str) -> Result<String, ControlError> {
    let mut out = String::new();
    let mut breaks = 0;
    for c in text.replace("\r\n", "\n").chars() {
        if c == '\n' {
            breaks += 1;
            if breaks <= 3 {
                out.push('\n');
            }
        } else if c == '\t' {
            breaks = 0;
            out.push(' ');
        } else if !c.is_control() && !invisible(c) {
            breaks = 0;
            out.push(c);
        }
    }
    let out = out.trim().to_string();
    if out.is_empty() {
        return Err(ControlError::bad_request("`text` is empty once control characters are removed"));
    }
    if out.chars().count() > MAX_TEXT_CHARS {
        let cut: String = out.chars().take(MAX_TEXT_CHARS - 3).collect();
        return Ok(format!("{}...", cut.trim_end()));
    }
    Ok(out)
}

fn invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// One button name as the panel may show it: line breaks, tabs and spaces become single spaces,
/// control characters and invisible marks are removed, and past [`MAX_LABEL_CHARS`] characters it is
/// cut and ends in "...". Empty is refused.
pub fn clean_label(label: &str) -> Result<String, ControlError> {
    let mut out = String::new();
    let mut gap = false;
    for c in label.chars() {
        if c.is_whitespace() {
            gap = !out.is_empty();
        } else if !c.is_control() && !invisible(c) {
            if gap {
                out.push(' ');
                gap = false;
            }
            out.push(c);
        }
    }
    if out.is_empty() {
        return Err(ControlError::bad_request("a button name in `labels` is empty once control characters are removed"));
    }
    if out.chars().count() > MAX_LABEL_CHARS {
        let cut: String = out.chars().take(MAX_LABEL_CHARS - 3).collect();
        return Ok(format!("{}...", cut.trim_end()));
    }
    Ok(out)
}

/// The script's button names, cleaned: one to [`MAX_LABELS`] of them.
pub fn clean_labels(labels: &[String]) -> Result<Vec<String>, ControlError> {
    if labels.is_empty() || labels.len() > MAX_LABELS {
        return Err(ControlError::bad_request(format!(
            "`labels` takes one to {MAX_LABELS} button names (got {})",
            labels.len()
        )));
    }
    labels.iter().map(|l| clean_label(l)).collect()
}

/// Typed text as it may be kept: control characters and invisible marks removed.
fn plain_line(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() && !invisible(*c)).collect()
}

/// The text a field may hold, or why not. Numbers are digits only, one to [`MAX_NUMBER_DIGITS`] of
/// them; text is cleaned of control characters and at most [`MAX_INPUT_CHARS`] characters.
fn check_input(text: &str, spec: &InputSpec) -> Option<String> {
    let line = plain_line(text);
    if spec.numeric {
        let ok = !line.is_empty() && line.len() <= MAX_NUMBER_DIGITS && line.bytes().all(|b| b.is_ascii_digit());
        return ok.then_some(line);
    }
    (line.chars().count() <= MAX_INPUT_CHARS).then_some(line)
}

/// The field's starting text for `ui.input`: cleaned, empty when absent. Over the limit, or not
/// digits for a number, is refused.
pub fn clean_default(default: Option<&str>, numeric: bool) -> Result<String, ControlError> {
    let Some(default) = default else { return Ok(String::new()) };
    let line = plain_line(default);
    if line.is_empty() {
        return Ok(line);
    }
    let spec = InputSpec { numeric, default: String::new() };
    check_input(&line, &spec).ok_or_else(|| {
        ControlError::bad_request(if numeric {
            "`default` must be digits only, at most 9, when `numeric` is true"
        } else {
            "`default` is longer than 200 characters"
        })
    })
}

/// Asks the owner on `bot`'s tab and waits for the answer. Any end other than a button press
/// (`run` cleared by a cancel, stop, tab close or disconnect, or the deadline) answers `cancel`;
/// only the deadline sets `timed_out`. A second question while one is open on the tab is `busy`.
pub fn ask(
    bot: &Arc<Bot>,
    text: String,
    buttons: Buttons,
    timeout: Duration,
    run: &AtomicBool,
) -> Result<Answer, ControlError> {
    ask_then(bot, text, buttons, timeout, run, || {})
}

/// [`ask`] that calls `opened` once the question is on the tab.
pub fn ask_then(
    bot: &Arc<Bot>,
    text: String,
    buttons: Buttons,
    timeout: Duration,
    run: &AtomicBool,
    opened: impl FnOnce(),
) -> Result<Answer, ControlError> {
    let (reply, timed_out) = wait(bot, text, Kind::Buttons(buttons), timeout, run, opened)?;
    let button = match reply {
        Some(Reply::Button(b)) => b,
        _ => Button::Cancel,
    };
    Ok(Answer { button, timed_out })
}

/// Like [`ask`] with the script's own button names (cleaned by [`clean_labels`]).
pub fn ask_labels(
    bot: &Arc<Bot>,
    text: String,
    labels: Vec<String>,
    timeout: Duration,
    run: &AtomicBool,
) -> Result<LabelAnswer, ControlError> {
    ask_labels_then(bot, text, labels, timeout, run, || {})
}

/// [`ask_labels`] that calls `opened` once the question is on the tab.
pub fn ask_labels_then(
    bot: &Arc<Bot>,
    text: String,
    labels: Vec<String>,
    timeout: Duration,
    run: &AtomicBool,
    opened: impl FnOnce(),
) -> Result<LabelAnswer, ControlError> {
    let (reply, timed_out) = wait(bot, text, Kind::Labels(labels), timeout, run, opened)?;
    let index = match reply {
        Some(Reply::Label(i)) => Some(i),
        _ => None,
    };
    Ok(LabelAnswer { index, timed_out })
}

/// Like [`ask`] for one line of typed text. Cancel, a timeout, stop, a closed tab and a
/// disconnect all answer `text: None`.
pub fn ask_input(
    bot: &Arc<Bot>,
    text: String,
    spec: InputSpec,
    timeout: Duration,
    run: &AtomicBool,
) -> Result<InputAnswer, ControlError> {
    ask_input_then(bot, text, spec, timeout, run, || {})
}

/// [`ask_input`] that calls `opened` once the question is on the tab.
pub fn ask_input_then(
    bot: &Arc<Bot>,
    text: String,
    spec: InputSpec,
    timeout: Duration,
    run: &AtomicBool,
    opened: impl FnOnce(),
) -> Result<InputAnswer, ControlError> {
    let (reply, timed_out) = wait(bot, text, Kind::Input(spec), timeout, run, opened)?;
    let text = match reply {
        Some(Reply::Text(t)) => Some(t),
        _ => None,
    };
    Ok(InputAnswer { text, timed_out })
}

/// Opens the question and blocks until it is answered, cancelled or out of time.
/// Returns the reply (`None` for any end but an answer) and whether the deadline ended it.
fn wait(
    bot: &Arc<Bot>,
    text: String,
    kind: Kind,
    timeout: Duration,
    run: &AtomicBool,
    opened: impl FnOnce(),
) -> Result<(Option<Reply>, bool), ControlError> {
    let (lock, cv) = &*OPEN;
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let deadline = Instant::now() + timeout.clamp(MIN_TIMEOUT, MAX_TIMEOUT);
    let mut open = lock.lock();
    open.retain(|o| o.bot.strong_count() > 0);
    if open.iter().any(|o| same_bot(o, bot)) {
        return Err(ControlError::new(ErrorCode::Busy, "a question is already open on this tab"));
    }
    open.push(Open {
        bot: Arc::downgrade(bot),
        question: Pending { id, text, kind, deadline },
        answer: None,
    });
    // Only a question that is now open is logged: a refused one leaves no line.
    opened();
    loop {
        let pos = open.iter().position(|o| o.question.id == id);
        let Some(pos) = pos else {
            // Only `ask` removes its own entry; gone means the tab's bot was dropped.
            return Ok((None, false));
        };
        if !run.load(Ordering::Acquire) {
            open.remove(pos);
            return Ok((None, false));
        }
        if open[pos].answer.is_some() {
            let reply = open.remove(pos).answer;
            return Ok((reply.filter(|r| !matches!(r, Reply::Button(Button::Cancel))), false));
        }
        let now = Instant::now();
        if now >= deadline {
            open.remove(pos);
            return Ok((None, true));
        }
        cv.wait_for(&mut open, SLICE.min(deadline - now));
    }
}

/// The question waiting on `bot`'s tab, for the panel to show.
pub fn pending(bot: &Bot) -> Option<Pending> {
    OPEN.0
        .lock()
        .iter()
        .find(|o| same_bot(o, bot) && o.answer.is_none())
        .map(|o| o.question.clone())
}

/// Records `reply` for question `id` when the question is still open and `accept` takes it.
fn give(bot: &Bot, id: u64, accept: impl FnOnce(&Kind) -> Option<Reply>) -> bool {
    let (lock, cv) = &*OPEN;
    let mut open = lock.lock();
    let Some(o) = open.iter_mut().find(|o| same_bot(o, bot) && o.question.id == id) else {
        return false;
    };
    if o.answer.is_some() || Instant::now() >= o.question.deadline {
        return false;
    }
    let Some(reply) = accept(&o.question.kind) else {
        return false;
    };
    o.answer = Some(reply);
    cv.notify_all();
    true
}

/// The owner's button for question `id`. Closing the panel is `Button::Cancel`, which any question
/// accepts and which answers it as cancelled. Returns false for an old question or a button a
/// button question did not offer.
pub fn answer(bot: &Bot, id: u64, button: Button) -> bool {
    give(bot, id, |kind| match kind {
        _ if button == Button::Cancel => Some(Reply::Button(button)),
        Kind::Buttons(set) if set.buttons().contains(&button) => Some(Reply::Button(button)),
        _ => None,
    })
}

/// The owner's click on custom button `index` of question `id`. False for an old question, a
/// question of another kind or a place past the last button.
pub fn answer_label(bot: &Bot, id: u64, index: usize) -> bool {
    give(bot, id, |kind| match kind {
        Kind::Labels(labels) if index < labels.len() => Some(Reply::Label(index)),
        _ => None,
    })
}

/// The owner's typed answer to question `id`. Control characters are removed first; a number that is
/// not one to nine digits, or text over 200 characters, is refused (false) and the question stays open.
pub fn answer_text(bot: &Bot, id: u64, text: &str) -> bool {
    give(bot, id, |kind| match kind {
        Kind::Input(spec) => check_input(text, spec).map(Reply::Text),
        _ => None,
    })
}

/// Whether `text` is something [`answer_text`] would take for `spec`; the panel greys OK until it is.
pub fn input_ok(text: &str, spec: &InputSpec) -> bool {
    check_input(text, spec).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cleaned_capped_and_never_empty() {
        assert_eq!(clean_text("a\u{7}b\u{202E}c\u{200B}\r\nd\n\n\n\n\ne\tf").unwrap(), "abc\nd\n\n\ne f");
        let long = "x".repeat(MAX_TEXT_CHARS + 50);
        let cut = clean_text(&long).unwrap();
        assert_eq!(cut.chars().count(), MAX_TEXT_CHARS);
        assert!(cut.ends_with("..."));
        assert!(clean_text(" \u{1b}\u{0}\n ").is_err());
    }

    #[test]
    fn the_panel_answers_one_open_question_per_tab() {
        let bot = Bot::new();
        let run = AtomicBool::new(true);
        let asker = {
            let bot = bot.clone();
            std::thread::spawn(move || ask(&bot, "Continue?".into(), Buttons::YesNo, Duration::from_secs(5), &AtomicBool::new(true)))
        };
        let shown = loop {
            if let Some(p) = pending(&bot) {
                break p;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!((shown.text.as_str(), shown.kind.clone()), ("Continue?", Kind::Buttons(Buttons::YesNo)));
        assert_eq!(
            ask(&bot, "again".into(), Buttons::Ok, Duration::from_secs(1), &run).unwrap_err().code,
            ErrorCode::Busy
        );
        assert!(!answer(&bot, shown.id, Button::Ok), "Ok was not offered");
        assert!(!answer(&bot, shown.id + 1000, Button::Yes), "wrong question");
        assert!(answer(&bot, shown.id, Button::Yes));
        assert_eq!(asker.join().unwrap().unwrap(), Answer { button: Button::Yes, timed_out: false });
        assert!(pending(&bot).is_none());
    }

    #[test]
    fn a_stop_or_the_deadline_answers_cancel() {
        let bot = Bot::new();
        let start = Instant::now();
        let a = ask(&bot, "t".into(), Buttons::Ok, Duration::from_millis(10), &AtomicBool::new(true)).unwrap();
        assert_eq!(a, Answer { button: Button::Cancel, timed_out: true });
        assert!(start.elapsed() >= MIN_TIMEOUT, "timeouts below 1 s are raised to 1 s");

        let run = Arc::new(AtomicBool::new(true));
        let stopper = {
            let run = run.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                run.store(false, Ordering::Release);
            })
        };
        let start = Instant::now();
        let a = ask(&bot, "t".into(), Buttons::Ok, Duration::from_secs(30), &run).unwrap();
        stopper.join().unwrap();
        assert_eq!(a, Answer { button: Button::Cancel, timed_out: false });
        assert!(start.elapsed() < Duration::from_millis(400), "{:?}", start.elapsed());
        assert!(pending(&bot).is_none());
    }

    fn wait_for(bot: &Bot) -> Pending {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(p) = pending(bot) {
                return p;
            }
            assert!(Instant::now() < end, "no question arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn button_names_are_cleaned_capped_and_counted() {
        assert_eq!(clean_label("  Farm\n it\t\u{1b}\u{200B} now ").unwrap(), "Farm it now");
        let long = clean_label(&"x".repeat(80)).unwrap();
        assert_eq!(long.chars().count(), MAX_LABEL_CHARS);
        assert!(long.ends_with("..."));
        let exact = "y".repeat(MAX_LABEL_CHARS);
        assert_eq!(clean_label(&exact).unwrap(), exact, "32 characters is kept whole");
        assert!(clean_label(" \u{7}\n ").is_err());
        let names: Vec<String> = ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect();
        assert_eq!(clean_labels(&names).unwrap().len(), 4);
        let five: Vec<String> = ["A", "B", "C", "D", "E"].iter().map(|s| s.to_string()).collect();
        assert!(clean_labels(&five).is_err(), "at most four");
        assert!(clean_labels(&[]).is_err());
    }

    #[test]
    fn a_custom_label_question_returns_the_one_clicked() {
        let bot = Bot::new();
        let labels: Vec<String> = ["Farm", "Skip", "Quit"].iter().map(|s| s.to_string()).collect();
        let asker = {
            let (bot, labels) = (bot.clone(), labels.clone());
            std::thread::spawn(move || ask_labels(&bot, "Next?".into(), labels, Duration::from_secs(5), &AtomicBool::new(true)))
        };
        let shown = wait_for(&bot);
        assert_eq!(shown.kind, Kind::Labels(labels));
        assert!(!answer(&bot, shown.id, Button::Ok), "a fixed button is not one of the script's");
        assert!(!answer_label(&bot, shown.id, 3), "past the last button");
        assert!(!answer_text(&bot, shown.id, "Farm"), "not a text question");
        assert!(answer_label(&bot, shown.id, 1));
        assert!(!answer_label(&bot, shown.id, 2), "already answered");
        assert_eq!(asker.join().unwrap().unwrap(), LabelAnswer { index: Some(1), timed_out: false });

        // Closing the panel is a cancel, and the helper sees no button.
        let asker = {
            let bot = bot.clone();
            std::thread::spawn(move || ask_labels(&bot, "Again?".into(), vec!["Yes".into()], Duration::from_secs(5), &AtomicBool::new(true)))
        };
        let shown = wait_for(&bot);
        assert!(answer(&bot, shown.id, Button::Cancel));
        assert_eq!(asker.join().unwrap().unwrap(), LabelAnswer { index: None, timed_out: false });
    }

    #[test]
    fn a_text_question_takes_only_what_its_field_allows() {
        let bot = Bot::new();
        let spec = InputSpec { numeric: true, default: "5".into() };
        let asker = {
            let (bot, spec) = (bot.clone(), spec.clone());
            std::thread::spawn(move || ask_input(&bot, "How many?".into(), spec, Duration::from_secs(5), &AtomicBool::new(true)))
        };
        let shown = wait_for(&bot);
        assert_eq!(shown.kind, Kind::Input(spec.clone()));
        for bad in ["", "12a", "-3", "1 2", "1234567890", "\u{0663}", "1.5"] {
            assert!(!answer_text(&bot, shown.id, bad), "{bad:?} must be refused");
            assert!(!input_ok(bad, &spec), "{bad:?}");
        }
        assert!(pending(&bot).is_some(), "a refused answer leaves the question open");
        assert!(!answer(&bot, shown.id, Button::Ok));
        assert!(!answer_label(&bot, shown.id, 0));
        assert!(!answer_text(&bot, shown.id + 99, "7"), "wrong question");
        assert!(answer_text(&bot, shown.id, "123456789"));
        let got = asker.join().unwrap().unwrap();
        assert_eq!(got, InputAnswer { text: Some("123456789".into()), timed_out: false });
        assert!(!format!("{got:?}").contains("123456789"), "Debug must hide the answer: {got:?}");

        // Free text: control characters go, 200 characters stay, 201 are refused.
        let free = InputSpec { numeric: false, default: String::new() };
        assert!(input_ok(&"a".repeat(MAX_INPUT_CHARS), &free));
        assert!(!input_ok(&"a".repeat(MAX_INPUT_CHARS + 1), &free));
        assert!(input_ok("", &free), "an empty text answer is allowed");
        let asker = {
            let bot = bot.clone();
            std::thread::spawn(move || ask_input(&bot, "Name?".into(), free, Duration::from_secs(5), &AtomicBool::new(true)))
        };
        let shown = wait_for(&bot);
        assert!(answer_text(&bot, shown.id, "Ana\u{1b}[2J\nB"));
        assert_eq!(asker.join().unwrap().unwrap().text.as_deref(), Some("Ana[2JB"));
    }

    #[test]
    fn a_text_question_answers_nothing_on_cancel_stop_and_timeout() {
        let bot = Bot::new();
        let spec = || InputSpec { numeric: false, default: String::new() };
        // Cancel.
        let asker = {
            let (bot, spec) = (bot.clone(), spec());
            std::thread::spawn(move || ask_input(&bot, "Name?".into(), spec, Duration::from_secs(5), &AtomicBool::new(true)))
        };
        let shown = wait_for(&bot);
        assert!(answer(&bot, shown.id, Button::Cancel));
        assert_eq!(asker.join().unwrap().unwrap(), InputAnswer { text: None, timed_out: false });
        // Stop.
        let run = Arc::new(AtomicBool::new(true));
        let asker = {
            let (bot, run, spec) = (bot.clone(), run.clone(), spec());
            std::thread::spawn(move || ask_input(&bot, "Name?".into(), spec, Duration::from_secs(30), &run))
        };
        wait_for(&bot);
        let t0 = Instant::now();
        run.store(false, Ordering::Release);
        assert_eq!(asker.join().unwrap().unwrap(), InputAnswer { text: None, timed_out: false });
        assert!(t0.elapsed() < Duration::from_millis(400), "{:?}", t0.elapsed());
        // Deadline.
        let got = ask_input(&bot, "Name?".into(), spec(), Duration::from_millis(10), &AtomicBool::new(true)).unwrap();
        assert_eq!(got, InputAnswer { text: None, timed_out: true });
        assert!(pending(&bot).is_none());
    }

    #[test]
    fn a_default_is_cleaned_and_must_fit_its_field() {
        assert_eq!(clean_default(None, true).unwrap(), "");
        assert_eq!(clean_default(Some("12"), true).unwrap(), "12");
        assert_eq!(clean_default(Some("a\u{7}b"), false).unwrap(), "ab");
        assert!(clean_default(Some("12x"), true).is_err());
        assert!(clean_default(Some(&"a".repeat(201)), false).is_err());
    }
}
