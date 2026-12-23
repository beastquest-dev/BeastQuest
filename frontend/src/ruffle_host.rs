//! Marshals `grimlite_bot::host::FlashHost` calls onto Ruffle's engine/main thread
//! and executes `Player::call_internal_interface`.

use grimlite_bot::host::{BotError, FlashArg, FlashHost};
use grimlite_bot::keys::{KeyPressPhase, VirtualKey, VirtualKeyAction};
use ruffle_core::Player;
use ruffle_core::events::{
    KeyDescriptor, KeyLocation, LogicalKey, NamedKey, PhysicalKey, PlayerEvent, TextControlCode,
};
use ruffle_core::external::Value as ExternalValue;
use serde_json::Value as JsonValue;
use std::collections::BTreeMap;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Weak};
use std::thread::ThreadId;
use std::time::Duration;

/// How long a game call may take before the caller gets an error instead of waiting forever
/// (a frozen movie, a window that stopped drawing). A call still in the queue by then is
/// dropped and never run; the answer of one already running goes nowhere.
pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// A pending call from a bot/worker thread to Ruffle's `Player`.
pub struct FlashCallRequest {
    pub name: String,
    pub args: Vec<FlashArg>,
    pub reply: SyncSender<Result<String, BotError>>,
    /// Alive while the caller waits. A caller that gave up may have done the same thing again
    /// since, so its old request must not run late.
    caller: Weak<()>,
}

/// Implements `FlashHost` by dispatching `FlashCallRequest`s to the winit/engine loop.
pub struct RuffleFlashHost {
    engine_thread: ThreadId,
    call_timeout: Duration,
    dispatch: Box<dyn Fn(FlashCallRequest) -> Result<(), String> + Send + Sync>,
}

impl RuffleFlashHost {
    pub fn new<F>(engine_thread: ThreadId, dispatch: F) -> Self
    where
        F: Fn(FlashCallRequest) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            engine_thread,
            call_timeout: DEFAULT_CALL_TIMEOUT,
            dispatch: Box::new(dispatch),
        }
    }

    /// Replaces `DEFAULT_CALL_TIMEOUT`.
    #[must_use]
    pub fn with_call_timeout(mut self, timeout: Duration) -> Self {
        self.call_timeout = timeout;
        self
    }
}

impl FlashHost for RuffleFlashHost {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        if std::thread::current().id() == self.engine_thread {
            return Err(BotError::FlashCall(
                name.to_string(),
                "cannot call Flash from the engine/UI thread (would deadlock)".to_string(),
            ));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let waiting = Arc::new(());
        let req = FlashCallRequest {
            name: name.to_string(),
            args: args.to_vec(),
            reply: tx,
            caller: Arc::downgrade(&waiting),
        };
        (self.dispatch)(req).map_err(|e| BotError::FlashCall(name.to_string(), e))?;
        let answer = rx.recv_timeout(self.call_timeout);
        drop(waiting);
        match answer {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(BotError::FlashCall(
                name.to_string(),
                format!(
                    "the game did not answer within {} ms",
                    self.call_timeout.as_millis()
                ),
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(BotError::FlashCall(
                name.to_string(),
                "player dropped reply".to_string(),
            )),
        }
    }
}

/// Runs on the engine/main thread to answer a `FlashCallRequest` against the active `Player`.
/// A request whose caller already gave up is dropped.
pub fn answer_flash_call(player: Option<&mut Player>, req: FlashCallRequest) {
    answer_if_wanted(req, |req| match player {
        Some(player) => {
            let ext_args: Vec<ExternalValue> = req.args.iter().map(flash_arg_to_external).collect();
            let val = player.call_internal_interface(&req.name, ext_args);
            Ok(external_to_string(&val))
        }
        None => Err(BotError::NoHost),
    });
}

fn answer_if_wanted(
    req: FlashCallRequest,
    run: impl FnOnce(&FlashCallRequest) -> Result<String, BotError>,
) {
    if req.caller.strong_count() == 0 {
        return;
    }
    let result = run(&req);
    let _ = req.reply.send(result);
}

fn flash_arg_to_external(arg: &FlashArg) -> ExternalValue {
    match arg {
        FlashArg::Null => ExternalValue::Null,
        FlashArg::Bool(b) => ExternalValue::Bool(*b),
        FlashArg::Number(n) => ExternalValue::Number(*n),
        FlashArg::String(s) => ExternalValue::String(s.clone()),
        FlashArg::Json(v) => json_to_external(v),
    }
}

fn json_to_external(v: &JsonValue) -> ExternalValue {
    match v {
        JsonValue::Null => ExternalValue::Null,
        JsonValue::Bool(b) => ExternalValue::Bool(*b),
        JsonValue::Number(n) => ExternalValue::Number(n.as_f64().unwrap_or(0.0)),
        JsonValue::String(s) => ExternalValue::String(s.clone()),
        JsonValue::Array(arr) => ExternalValue::List(arr.iter().map(json_to_external).collect()),
        JsonValue::Object(map) => {
            let mut out = BTreeMap::new();
            for (k, val) in map {
                out.insert(k.clone(), json_to_external(val));
            }
            ExternalValue::Object(out)
        }
    }
}

fn external_to_string(v: &ExternalValue) -> String {
    match v {
        ExternalValue::Undefined | ExternalValue::Null => String::new(),
        ExternalValue::Bool(b) => b.to_string(),
        ExternalValue::Number(n) => n.to_string(),
        ExternalValue::String(s) => s.clone(),
        ExternalValue::Object(_) | ExternalValue::List(_) => format!("{v:?}"),
    }
}

/// Dispatches a [`VirtualKeyAction`] onto Ruffle's `Player` using the same
/// `KeyDown` / `TextControl` / `TextInput` / `KeyUp` event sequence as hardware input.
pub fn dispatch_virtual_key(player: &mut Player, action: VirtualKeyAction) {
    let (key, text_control, text_char) = virtual_key_to_ruffle(action.key);
    let send_down = |p: &mut Player| {
        p.handle_event(PlayerEvent::KeyDown { key });
        if let Some(code) = text_control {
            p.handle_event(PlayerEvent::TextControl { code });
        } else if let Some(codepoint) = text_char {
            p.handle_event(PlayerEvent::TextInput { codepoint });
        }
    };
    match action.phase {
        KeyPressPhase::Down => send_down(player),
        KeyPressPhase::Up => {
            player.handle_event(PlayerEvent::KeyUp { key });
        }
        KeyPressPhase::Tap => {
            send_down(player);
            player.handle_event(PlayerEvent::KeyUp { key });
        }
    }
}

fn virtual_key_to_ruffle(
    vk: VirtualKey,
) -> (KeyDescriptor, Option<TextControlCode>, Option<char>) {
    let char_spec = |physical_key: PhysicalKey, ch: char| {
        (
            KeyDescriptor {
                physical_key,
                logical_key: LogicalKey::Character(ch),
                key_location: KeyLocation::Standard,
            },
            None,
            Some(ch),
        )
    };
    let named_spec =
        |physical_key: PhysicalKey, named: NamedKey, ctrl: Option<TextControlCode>| {
            (
                KeyDescriptor {
                    physical_key,
                    logical_key: LogicalKey::Named(named),
                    key_location: KeyLocation::Standard,
                },
                ctrl,
                None,
            )
        };

    match vk {
        VirtualKey::Digit1 => char_spec(PhysicalKey::Digit1, '1'),
        VirtualKey::Digit2 => char_spec(PhysicalKey::Digit2, '2'),
        VirtualKey::Digit3 => char_spec(PhysicalKey::Digit3, '3'),
        VirtualKey::Digit4 => char_spec(PhysicalKey::Digit4, '4'),
        VirtualKey::Digit5 => char_spec(PhysicalKey::Digit5, '5'),
        VirtualKey::Digit6 => char_spec(PhysicalKey::Digit6, '6'),
        VirtualKey::Digit7 => char_spec(PhysicalKey::Digit7, '7'),
        VirtualKey::Digit8 => char_spec(PhysicalKey::Digit8, '8'),
        VirtualKey::Digit9 => char_spec(PhysicalKey::Digit9, '9'),
        VirtualKey::Digit0 => char_spec(PhysicalKey::Digit0, '0'),
        VirtualKey::Space => char_spec(PhysicalKey::Space, ' '),
        VirtualKey::Enter => named_spec(
            PhysicalKey::Enter,
            NamedKey::Enter,
            Some(TextControlCode::Enter),
        ),
        VirtualKey::Escape => named_spec(PhysicalKey::Escape, NamedKey::Escape, None),
        VirtualKey::Tab => named_spec(PhysicalKey::Tab, NamedKey::Tab, None),
        VirtualKey::Backspace => named_spec(
            PhysicalKey::Backspace,
            NamedKey::Backspace,
            Some(TextControlCode::Backspace),
        ),
        VirtualKey::Delete => named_spec(
            PhysicalKey::Delete,
            NamedKey::Delete,
            Some(TextControlCode::Delete),
        ),
        VirtualKey::ArrowUp => named_spec(PhysicalKey::ArrowUp, NamedKey::ArrowUp, None),
        VirtualKey::ArrowDown => named_spec(PhysicalKey::ArrowDown, NamedKey::ArrowDown, None),
        VirtualKey::ArrowLeft => named_spec(
            PhysicalKey::ArrowLeft,
            NamedKey::ArrowLeft,
            Some(TextControlCode::MoveLeft),
        ),
        VirtualKey::ArrowRight => named_spec(
            PhysicalKey::ArrowRight,
            NamedKey::ArrowRight,
            Some(TextControlCode::MoveRight),
        ),
        VirtualKey::F1 => named_spec(PhysicalKey::F1, NamedKey::F1, None),
        VirtualKey::F2 => named_spec(PhysicalKey::F2, NamedKey::F2, None),
        VirtualKey::F3 => named_spec(PhysicalKey::F3, NamedKey::F3, None),
        VirtualKey::F4 => named_spec(PhysicalKey::F4, NamedKey::F4, None),
        VirtualKey::F5 => named_spec(PhysicalKey::F5, NamedKey::F5, None),
        VirtualKey::F6 => named_spec(PhysicalKey::F6, NamedKey::F6, None),
        VirtualKey::F7 => named_spec(PhysicalKey::F7, NamedKey::F7, None),
        VirtualKey::F8 => named_spec(PhysicalKey::F8, NamedKey::F8, None),
        VirtualKey::F9 => named_spec(PhysicalKey::F9, NamedKey::F9, None),
        VirtualKey::F10 => named_spec(PhysicalKey::F10, NamedKey::F10, None),
        VirtualKey::F11 => named_spec(PhysicalKey::F11, NamedKey::F11, None),
        VirtualKey::F12 => named_spec(PhysicalKey::F12, NamedKey::F12, None),
        VirtualKey::LetterA => char_spec(PhysicalKey::KeyA, 'a'),
        VirtualKey::LetterB => char_spec(PhysicalKey::KeyB, 'b'),
        VirtualKey::LetterC => char_spec(PhysicalKey::KeyC, 'c'),
        VirtualKey::LetterD => char_spec(PhysicalKey::KeyD, 'd'),
        VirtualKey::LetterE => char_spec(PhysicalKey::KeyE, 'e'),
        VirtualKey::LetterF => char_spec(PhysicalKey::KeyF, 'f'),
        VirtualKey::LetterG => char_spec(PhysicalKey::KeyG, 'g'),
        VirtualKey::LetterH => char_spec(PhysicalKey::KeyH, 'h'),
        VirtualKey::LetterI => char_spec(PhysicalKey::KeyI, 'i'),
        VirtualKey::LetterJ => char_spec(PhysicalKey::KeyJ, 'j'),
        VirtualKey::LetterK => char_spec(PhysicalKey::KeyK, 'k'),
        VirtualKey::LetterL => char_spec(PhysicalKey::KeyL, 'l'),
        VirtualKey::LetterM => char_spec(PhysicalKey::KeyM, 'm'),
        VirtualKey::LetterN => char_spec(PhysicalKey::KeyN, 'n'),
        VirtualKey::LetterO => char_spec(PhysicalKey::KeyO, 'o'),
        VirtualKey::LetterP => char_spec(PhysicalKey::KeyP, 'p'),
        VirtualKey::LetterQ => char_spec(PhysicalKey::KeyQ, 'q'),
        VirtualKey::LetterR => char_spec(PhysicalKey::KeyR, 'r'),
        VirtualKey::LetterS => char_spec(PhysicalKey::KeyS, 's'),
        VirtualKey::LetterT => char_spec(PhysicalKey::KeyT, 't'),
        VirtualKey::LetterU => char_spec(PhysicalKey::KeyU, 'u'),
        VirtualKey::LetterV => char_spec(PhysicalKey::KeyV, 'v'),
        VirtualKey::LetterW => char_spec(PhysicalKey::KeyW, 'w'),
        VirtualKey::LetterX => char_spec(PhysicalKey::KeyX, 'x'),
        VirtualKey::LetterY => char_spec(PhysicalKey::KeyY, 'y'),
        VirtualKey::LetterZ => char_spec(PhysicalKey::KeyZ, 'z'),
    }
}

#[cfg(test)]
mod call_timeout_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    #[test]
    fn a_call_the_player_never_answers_times_out() {
        // The engine thread is some other thread; this test thread is a worker.
        let engine = std::thread::spawn(|| std::thread::current().id()).join().unwrap();
        let parked: Arc<Mutex<Vec<FlashCallRequest>>> = Arc::default();
        let keep = parked.clone();
        let host = RuffleFlashHost::new(engine, move |req| {
            keep.lock().unwrap().push(req);
            Ok(())
        })
        .with_call_timeout(Duration::from_millis(150));
        let t0 = Instant::now();
        let err = host.call("isLoggedIn", &[]).unwrap_err();
        assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
        assert!(err.to_string().contains("did not answer"), "{err}");
        // The game wakes up with the request still queued: it is dropped, not run late.
        let late = parked.lock().unwrap().pop().unwrap();
        answer_if_wanted(late, |_| panic!("ran a request nobody waits for"));
    }

    #[test]
    fn answered_calls_still_return() {
        let engine = std::thread::spawn(|| std::thread::current().id()).join().unwrap();
        let host = RuffleFlashHost::new(engine, |req| {
            std::thread::spawn(move || answer_if_wanted(req, |_| Ok("true".into())));
            Ok(())
        });
        assert_eq!(host.call("isLoggedIn", &[]).unwrap(), "true");
    }
}
