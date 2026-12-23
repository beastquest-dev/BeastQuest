//! A running Skua script's questions in the Farm window: a message box with the
//! panel's own buttons or with the script's own button names (`ui.message_box`), and one line of
//! typed text (`ui.input`). Nothing here opens a system dialog or takes focus from the game.
//!
//! The question text and the script's button names are the helper's words: shown as plain text
//! under a fixed title, never acted on, never logged. What the owner types stays in [`Draft`]
//! until it is sent, and is cleared the moment it is.
use super::*;
use grimlite_bot::control::prompt::{self, Button, InputSpec, Kind};

/// The last question shown in this window and any unsent text.
#[derive(Default)]
pub(super) struct Draft {
    /// The question this text belongs to; a new question starts a new draft.
    id: u64,
    text: String,
}

impl Draft {
    fn start(&mut self, id: u64, default: &str) {
        if self.id == id {
            return;
        }
        self.id = id;
        self.text = default.to_string();
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn close(&mut self, bot: &Bot) {
        // A second question may already have replaced the one the owner closed.
        if self.id != 0 {
            prompt::answer(bot, self.id, Button::Cancel);
            self.clear();
        }
    }
}

/// What the panel offers for the open question.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Controls {
    /// The panel's own button names.
    Buttons(Vec<(&'static str, Button)>),
    /// The script's button names, answered by their place, then the panel's own Cancel when none of
    /// the names already says so.
    Labels { names: Vec<String>, cancel: bool },
    /// A one-line field, with OK and Cancel.
    Input(InputSpec),
}

/// What the run panel shows for a running script's question.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PromptView {
    /// A question waits, but a password is on screen: only say that one waits.
    Held,
    Ask {
        id: u64,
        title: String,
        text: String,
        controls: Controls,
        seconds_left: u64,
    },
}

/// The running script's waiting question as the panel shows it, or `Held` while a password is on
/// screen. The title is fixed and names the file from the launcher's own record, never the
/// helper's words; the text is the helper's, already cleaned, and is shown, never logged.
pub(super) fn prompt_view(bot: &Bot, script: Option<&str>, hold: bool) -> Option<PromptView> {
    let pending = prompt::pending(bot)?;
    if hold {
        return Some(PromptView::Held);
    }
    let title = match script {
        Some(name) if !name.is_empty() => format!("Message from the running script ({name})"),
        _ => "Message from the running script".to_string(),
    };
    let label = |b: Button| match b {
        Button::Ok => "OK",
        Button::Cancel => "Cancel",
        Button::Yes => "Yes",
        Button::No => "No",
    };
    let controls = match pending.kind {
        Kind::Buttons(set) => Controls::Buttons(set.buttons().iter().map(|&b| (label(b), b)).collect()),
        Kind::Labels(names) => {
            let cancel = !names.iter().any(|n| n.eq_ignore_ascii_case("cancel"));
            Controls::Labels { names, cancel }
        }
        Kind::Input(spec) => Controls::Input(spec),
    };
    let left = pending.deadline.saturating_duration_since(std::time::Instant::now());
    Some(PromptView::Ask {
        id: pending.id,
        title,
        text: pending.text,
        controls,
        seconds_left: left.as_secs_f64().ceil() as u64,
    })
}

/// The owner's button for question `id`; false when the question is gone or did not offer it.
pub(super) fn answer_prompt(bot: &Bot, id: u64, button: Button) -> bool {
    prompt::answer(bot, id, button)
}

/// Sends the draft as the answer to text question `id` when the field allows it. The draft is
/// cleared either way the question ends; a refused answer stays in the field to be fixed.
fn send_text(bot: &Bot, id: u64, spec: &InputSpec, draft: &mut Draft) -> bool {
    if !prompt::input_ok(&draft.text, spec) {
        return false;
    }
    let sent = prompt::answer_text(bot, id, &draft.text);
    if sent {
        draft.clear();
    }
    sent
}

/// The question a running script asked, drawn at the top of the Farm window: no native dialog
/// and no focus taken. While a password is on screen it only says one waits.
pub(super) fn show(ui: &mut Ui, bot: &Bot, view: &PromptView, draft: &mut Draft) {
    ui.add_space(crate::theme::Space::XS);
    egui::Frame::new()
        .fill(theme::Palette::BG_DROPDOWN)
        .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::ACCENT_PRIMARY_BORDER))
        .corner_radius(crate::theme::Radius::SMALL)
        .inner_margin(crate::theme::Pad::BANNER)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            match view {
                PromptView::Held => {
                    ui.label(
                        RichText::new("The running script is waiting for an answer. It shows once no password is on screen.")
                            .small()
                            .color(theme::Palette::TEXT_MUTED),
                    );
                }
                PromptView::Ask { id, title, text, controls, seconds_left } => {
                    ui.label(RichText::new(title).small().strong().color(theme::Palette::TEXT_TITLE));
                    ui.add_space(crate::theme::Space::XS);
                    ScrollArea::vertical()
                        .id_salt(("question", id))
                        .max_height(120.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new(text).color(theme::Palette::TEXT_PRIMARY));
                        });
                    ui.add_space(crate::theme::Space::SM);
                    match controls {
                        Controls::Input(spec) => show_input(ui, bot, *id, spec, *seconds_left, draft),
                        other => {
                            draft.start(*id, "");
                            show_buttons(ui, bot, *id, other, *seconds_left);
                        }
                    }
                }
            }
        });
    ui.add_space(crate::theme::Space::XS);
}

fn countdown(ui: &mut Ui, seconds_left: u64) {
    ui.label(
        RichText::new(format!("Cancels by itself in {seconds_left} s."))
            .small()
            .color(theme::Palette::TEXT_MUTED),
    );
}

fn show_buttons(ui: &mut Ui, bot: &Bot, id: u64, controls: &Controls, seconds_left: u64) {
    ui.horizontal_wrapped(|ui| {
        match controls {
            Controls::Buttons(buttons) => {
                for (label, button) in buttons {
                    if ui.button(*label).clicked() {
                        answer_prompt(bot, id, *button);
                    }
                }
            }
            Controls::Labels { names, cancel } => {
                for (index, name) in names.iter().enumerate() {
                    if ui.button(name).clicked() {
                        prompt::answer_label(bot, id, index);
                    }
                }
                if *cancel && ui.button("Cancel").clicked() {
                    answer_prompt(bot, id, Button::Cancel);
                }
            }
            Controls::Input(_) => {}
        }
        countdown(ui, seconds_left);
    });
}

/// One line of text (digits only for a number), OK and Cancel. OK waits until the field holds what
/// the question allows; Enter in the field presses it.
fn show_input(ui: &mut Ui, bot: &Bot, id: u64, spec: &InputSpec, seconds_left: u64, draft: &mut Draft) {
    draft.start(id, &spec.default);
    let limit = if spec.numeric { prompt::MAX_NUMBER_DIGITS } else { prompt::MAX_INPUT_CHARS };
    let mut submit = false;
    ui.horizontal_wrapped(|ui| {
        let field = egui::TextEdit::singleline(&mut draft.text)
            .id_salt(("script_answer", id))
            .char_limit(limit)
            .hint_text(if spec.numeric { "Digits only" } else { "Type your answer" })
            .desired_width(240.0);
        let response = ui.add(field);
        if spec.numeric {
            draft.text.retain(|c| c.is_ascii_digit());
        }
        let ok = prompt::input_ok(&draft.text, spec);
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if ok {
                submit = true;
            } else {
                response.request_focus();
            }
        }
        if ui.add_enabled(ok, egui::Button::new("OK")).clicked() {
            submit = true;
        }
        if ui.button("Cancel").clicked() {
            draft.clear();
            answer_prompt(bot, id, Button::Cancel);
        }
    });
    if submit {
        send_text(bot, id, spec, draft);
    }
    countdown(ui, seconds_left);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    /// Asks on `bot` from another thread, as a running script's `ui.input` does.
    fn ask_text(bot: &Arc<Bot>, text: &str, spec: InputSpec) -> std::thread::JoinHandle<prompt::InputAnswer> {
        let (bot, text) = (bot.clone(), text.to_string());
        std::thread::spawn(move || {
            let run = AtomicBool::new(true);
            prompt::ask_input(&bot, text, spec, Duration::from_secs(30), &run).unwrap()
        })
    }

    fn ask_names(bot: &Arc<Bot>, names: &[&str]) -> std::thread::JoinHandle<prompt::LabelAnswer> {
        let (bot, names) = (bot.clone(), names.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        std::thread::spawn(move || {
            let run = AtomicBool::new(true);
            prompt::ask_labels(&bot, "Next?".into(), names, Duration::from_secs(30), &run).unwrap()
        })
    }

    fn wait_pending(bot: &Bot) -> prompt::Pending {
        let t0 = Instant::now();
        loop {
            if let Some(p) = prompt::pending(bot) {
                return p;
            }
            assert!(t0.elapsed() < Duration::from_secs(5), "no question arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// One frame of the panel with `events` typed or pressed; returns every text drawn.
    fn frame(ctx: &Context, bot: &Bot, draft: &mut Draft, events: Vec<egui::Event>) -> Vec<String> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 400.0))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            if let Some(view) = prompt_view(bot, Some("Tools/TreasureChestSpam.cs"), false) {
                show(ui, bot, &view, draft);
            }
        });
        out.textures_delta.clear();
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) => {
                    let name = t.galley.text().to_string();
                    ctx.data_mut(|d| d.insert_temp(egui::Id::new(&name), t.pos + t.galley.size() * 0.5));
                    Some(name)
                }
                _ => None,
            })
            .collect()
    }

    fn click(ctx: &Context, bot: &Bot, draft: &mut Draft, label: &str) {
        let pos = ctx.data(|d| d.get_temp::<egui::Pos2>(egui::Id::new(label))).expect("label was drawn");
        for pressed in [true, false] {
            frame(ctx, bot, draft, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            }]);
        }
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn a_text_question_shows_under_the_launchers_name_with_its_default() {
        let bot = Bot::new();
        let spec = InputSpec { numeric: true, default: "50".into() };
        let h = ask_text(&bot, "How many keys?", spec.clone());
        let p = wait_pending(&bot);
        let Some(PromptView::Ask { id, title, text, controls, .. }) = prompt_view(&bot, Some("TreasureChestSpam.cs"), false) else {
            panic!("no question shown");
        };
        assert_eq!((id, title.as_str(), text.as_str()), (p.id, "Message from the running script (TreasureChestSpam.cs)", "How many keys?"));
        assert_eq!(controls, Controls::Input(spec));
        // A password on screen: the question waits, its text hidden.
        assert_eq!(prompt_view(&bot, Some("x.cs"), true), Some(PromptView::Held));
        assert!(answer_prompt(&bot, id, Button::Cancel));
        assert_eq!(h.join().unwrap().text, None);
    }

    /// SR-3 panel half: the owner types in the run panel, Enter answers, and the script gets the text.
    #[test]
    fn typing_in_the_run_panel_answers_the_script() {
        let bot = Bot::new();
        let h = ask_text(&bot, "Name the bot", InputSpec { numeric: false, default: "Bot".into() });
        wait_pending(&bot);
        let ctx = Context::default();
        let mut draft = Draft::default();
        let texts = frame(&ctx, &bot, &mut draft, vec![]);
        assert!(texts.iter().any(|t| t == "Name the bot"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Bot"), "the field starts with the default: {texts:?}");
        assert!(texts.iter().any(|t| t == "OK") && texts.iter().any(|t| t == "Cancel"), "{texts:?}");
        frame(&ctx, &bot, &mut draft, vec![egui::Event::Text("unrelated".into())]);
        assert_eq!(draft.text, "Bot", "the script must not take keyboard focus");
        click(&ctx, &bot, &mut draft, "Bot");
        frame(&ctx, &bot, &mut draft, vec![key(egui::Key::End), egui::Event::Text("Alpha".into())]);
        assert_eq!(draft.text, "BotAlpha");
        frame(&ctx, &bot, &mut draft, vec![key(egui::Key::Enter)]);
        let got = h.join().unwrap();
        assert_eq!(got.text.as_deref(), Some("BotAlpha"));
        assert!(draft.text.is_empty(), "the draft is cleared once sent");
        assert!(prompt::pending(&bot).is_none());
    }

    /// A number takes digits only; OK stays shut until the field is a valid number.
    #[test]
    fn a_numeric_field_keeps_digits_only_and_holds_ok_until_valid() {
        let bot = Bot::new();
        let spec = InputSpec { numeric: true, default: String::new() };
        let h = ask_text(&bot, "How many?", spec.clone());
        let p = wait_pending(&bot);
        let ctx = Context::default();
        let mut draft = Draft::default();
        frame(&ctx, &bot, &mut draft, vec![]);
        click(&ctx, &bot, &mut draft, "Digits only");
        frame(&ctx, &bot, &mut draft, vec![egui::Event::Text("1a2 b-3.".into())]);
        assert_eq!(draft.text, "123", "letters, spaces, signs and points never stay in the field");
        // Too many digits are cut at nine.
        frame(&ctx, &bot, &mut draft, vec![egui::Event::Text("45678901234".into())]);
        assert_eq!(draft.text, "123456789");
        // An empty field cannot be sent, by Enter or by the helper's own check.
        draft.text.clear();
        frame(&ctx, &bot, &mut draft, vec![key(egui::Key::Enter)]);
        assert!(prompt::pending(&bot).is_some(), "an empty number is not an answer");
        assert!(!send_text(&bot, p.id, &spec, &mut draft));
        // The host refuses what the panel should never send.
        assert!(!prompt::answer_text(&bot, p.id, "12x"));
        frame(&ctx, &bot, &mut draft, vec![egui::Event::Text("7".into())]);
        click(&ctx, &bot, &mut draft, "OK");
        assert_eq!(h.join().unwrap().text.as_deref(), Some("7"));
    }

    /// Cancel from the panel answers the script "cancelled" and clears what was typed.
    #[test]
    fn cancel_answers_nothing_and_forgets_the_draft() {
        let bot = Bot::new();
        let h = ask_text(&bot, "Name?", InputSpec { numeric: false, default: String::new() });
        wait_pending(&bot);
        let ctx = Context::default();
        let mut draft = Draft::default();
        frame(&ctx, &bot, &mut draft, vec![]);
        click(&ctx, &bot, &mut draft, "Type your answer");
        frame(&ctx, &bot, &mut draft, vec![egui::Event::Text("secret".into())]);
        assert_eq!(draft.text, "secret");
        click(&ctx, &bot, &mut draft, "Cancel");
        assert!(draft.text.is_empty());
        assert_eq!(h.join().unwrap(), prompt::InputAnswer { text: None, timed_out: false });
        // The next question starts from its own default, not from the last text.
        let h = ask_text(&bot, "Again?", InputSpec { numeric: false, default: "x".into() });
        let q = wait_pending(&bot);
        frame(&ctx, &bot, &mut draft, vec![]);
        assert_eq!(draft.text, "x");
        assert!(answer_prompt(&bot, q.id, Button::Cancel));
        h.join().unwrap();
    }

    /// SR-5 panel half: the script's own button names show, in order, with the panel's own Cancel.
    #[test]
    fn custom_button_names_show_and_the_clicked_one_is_returned() {
        let bot = Bot::new();
        let h = ask_names(&bot, &["Farm", "Skip", "Quit"]);
        wait_pending(&bot);
        let Some(PromptView::Ask { controls, .. }) = prompt_view(&bot, Some("x.cs"), false) else {
            panic!("no question shown");
        };
        assert_eq!(controls, Controls::Labels { names: vec!["Farm".into(), "Skip".into(), "Quit".into()], cancel: true });
        let ctx = Context::default();
        let texts = frame(&ctx, &bot, &mut Draft::default(), vec![]);
        for name in ["Farm", "Skip", "Quit", "Cancel"] {
            assert!(texts.iter().any(|t| t == name), "{name} missing in {texts:?}");
        }
        assert!(!texts.iter().any(|t| t == "OK" || t == "Yes"), "the panel's own set is not drawn: {texts:?}");
        click(&ctx, &bot, &mut Draft::default(), "Skip");
        assert_eq!(h.join().unwrap(), prompt::LabelAnswer { index: Some(1), timed_out: false });

        // A script that names its own Cancel does not get a second one.
        let h = ask_names(&bot, &["Go", "cancel"]);
        let q = wait_pending(&bot);
        let Some(PromptView::Ask { controls, .. }) = prompt_view(&bot, None, false) else {
            panic!("no question shown");
        };
        assert_eq!(controls, Controls::Labels { names: vec!["Go".into(), "cancel".into()], cancel: false });
        assert!(answer_prompt(&bot, q.id, Button::Cancel));
        assert_eq!(h.join().unwrap().index, None);
    }
}
