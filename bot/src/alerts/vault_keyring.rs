//! The Linux desktop's keyring, through the Secret Service that GNOME, KDE and KeePassXC offer.
//! The service may be missing, locked or stuck, so each call has a deadline and a plain answer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use parking_lot::Mutex;
use secret_service::blocking::{Collection, SecretService};
use secret_service::{EncryptionType, Error};

#[cfg(test)]
const LABEL: &str = "BeastQuest Discord alerts";
/// How the entry is found again.
#[cfg(test)]
const ATTRIBUTES: [(&str, &str); 2] = [("application", "BeastQuest"), ("purpose", "discord-alerts")];
/// How long the owner waits for an answer.
const DEADLINE: Duration = Duration::from_secs(5);

const NO_KEYRING: &str = "this desktop has no keyring running";
const NO_DEFAULT: &str = "this desktop has no default keyring yet. Create one in your password app";
const LOCKED: &str = "it is locked. Unlock it in the window that opens or in your password app, then try again";
const NO_ANSWER: &str = "it did not answer in time";

/// One call at a time, so an old slow one never lands after a newer one.
static TURN: Mutex<()> = Mutex::new(());
/// Whether the owner is being asked to unlock it.
static ASKING: AtomicBool = AtomicBool::new(false);

const RUNNING: u8 = 0;
const FINISHED: u8 = 1;
const GIVEN_UP: u8 = 2;

/// Whether the caller still waits for the answer.
#[derive(Clone)]
struct Wait(Arc<AtomicU8>);

impl Wait {
    fn over(&self) -> bool {
        self.0.load(Ordering::SeqCst) == GIVEN_UP
    }

    /// True once, for whichever side comes first.
    fn claim(&self, as_what: u8) -> bool {
        self.0.compare_exchange(RUNNING, as_what, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }
}

/// Runs `job` on a thread of its own and waits for it until the deadline. A job that is still
/// running then goes on alone; it asks `Wait` before and after it changes anything.
fn within<T: Send + 'static>(
    deadline: Duration,
    turn: &'static Mutex<()>,
    job: impl FnOnce(&Wait) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let wait = Wait(Arc::new(AtomicU8::new(RUNNING)));
    let (send, answer) = mpsc::channel();
    let theirs = wait.clone();
    std::thread::Builder::new()
        .name("keyring".into())
        .spawn(move || {
            let _turn = turn.lock();
            if !theirs.over() {
                let _ = send.send(job(&theirs));
            }
        })
        .map_err(|_| NO_ANSWER.to_string())?;
    match answer.recv_timeout(deadline) {
        Ok(answer) => answer,
        // The change was made just before the deadline: its answer is on the way.
        Err(_) if !wait.claim(GIVEN_UP) => answer.recv().unwrap_or_else(|_| Err(NO_ANSWER.into())),
        Err(_) => Err(NO_ANSWER.into()),
    }
}

/// In our own words: the service's own text is not shown.
fn why(e: Error) -> String {
    match e {
        Error::Locked | Error::Prompt | Error::PromptDisconnected => LOCKED.into(),
        Error::NoResult => NO_DEFAULT.into(),
        Error::Unavailable | Error::Zbus(_) | Error::ZbusFdo(_) => NO_KEYRING.into(),
        _ => "it said no".into(),
    }
}

fn connect() -> Result<SecretService<'static>, String> {
    SecretService::connect(EncryptionType::Dh).map_err(why)
}

/// Opens the desktop's own unlock window and leaves it open for as long as the owner likes.
fn ask_to_unlock() {
    if ASKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let asked = std::thread::Builder::new().name("keyring unlock".into()).spawn(|| {
        if let Ok(service) = connect() {
            let _ = service.get_default_collection().and_then(|c| c.unlock());
        }
        ASKING.store(false, Ordering::SeqCst);
    });
    if asked.is_err() {
        ASKING.store(false, Ordering::SeqCst);
    }
}

/// Removes our entries from the keyring.
fn clear(service: &SecretService<'_>, purpose: &'static str) -> Result<(), String> {
    let attrs = HashMap::from([("application", "BeastQuest"), ("purpose", purpose)]);
    let found = service.search_items(attrs).map_err(why)?;
    if !found.locked.is_empty() {
        ask_to_unlock();
        return Err(LOCKED.into());
    }
    found.unlocked.iter().try_for_each(|item| item.delete()).map_err(why)
}

pub struct Keyring {
    pub label: &'static str,
    pub purpose: &'static str,
}

impl super::Vault for Keyring {
    fn lasts(&self) -> bool {
        true
    }

    /// Never opens a window: this runs when the app starts.
    fn read(&self) -> Result<Option<String>, String> {
        let purpose = self.purpose;
        within(DEADLINE, &TURN, move |_| {
            let service = connect()?;
            let attrs = HashMap::from([("application", "BeastQuest"), ("purpose", purpose)]);
            let found = service.search_items(attrs).map_err(why)?;
            match found.unlocked.first() {
                Some(item) => Ok(String::from_utf8(item.get_secret().map_err(why)?).ok()),
                None if found.locked.is_empty() => Ok(None),
                None => Err("it is locked. Unlock it in your password app, then try again".into()),
            }
        })
    }

    fn write(&self, secret: &str) -> Result<(), String> {
        let secret = secret.to_string();
        let label = self.label;
        let purpose = self.purpose;
        within(DEADLINE, &TURN, move |wait| {
            let service = connect()?;
            let keyring: Collection<'_> = service.get_default_collection().map_err(why)?;
            if keyring.is_locked().map_err(why)? {
                ask_to_unlock();
                return Err(LOCKED.into());
            }
            if wait.over() {
                return Err(NO_ANSWER.into());
            }
            let attrs = HashMap::from([("application", "BeastQuest"), ("purpose", purpose)]);
            let made =
                keyring.create_item(label, attrs, secret.as_bytes(), true, "text/plain").map_err(why);
            // The owner was already told it is not saved, so it must not be there at the next launch.
            if !wait.claim(FINISHED) {
                let _ = clear(&service, purpose);
                return Err(NO_ANSWER.into());
            }
            made.map(|_| ())
        })
    }

    fn delete(&self) -> Result<(), String> {
        let purpose = self.purpose;
        within(DEADLINE, &TURN, move |_| clear(&connect()?, purpose))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Vault;
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_stuck_keyring_answers_at_the_deadline_and_a_late_change_is_undone() {
        static TURN: Mutex<()> = Mutex::new(());
        let (told, late) = mpsc::channel();
        let started = Instant::now();
        let answer: Result<(), String> = within(Duration::from_millis(50), &TURN, move |wait| {
            std::thread::sleep(Duration::from_millis(400));
            told.send(wait.claim(FINISHED)).unwrap();
            Ok(())
        });
        assert_eq!(answer, Err(NO_ANSWER.into()));
        assert!(started.elapsed() < Duration::from_millis(350));
        // The next call waits its turn, and gives up in time too.
        assert_eq!(within(Duration::from_millis(50), &TURN, |_| Ok(1)), Err(NO_ANSWER.into()));
        assert!(!late.recv().unwrap(), "the late job knows nobody waits any more");
        assert_eq!(within(DEADLINE, &TURN, |_| Ok(1)), Ok(1));
    }

    /// Needs a keyring of its own: docs/LINUX.md has the commands for each case.
    #[test]
    #[ignore = "talks to the desktop's keyring"]
    fn the_real_keyring() {
        let started = Instant::now();
        let secret = "a made-up secret";
        let kr = Keyring { label: LABEL, purpose: ATTRIBUTES[1].1 };
        match std::env::var("BQ_KEYRING_CASE").as_deref() {
            Ok("missing") => {
                assert_eq!(kr.read(), Err(NO_KEYRING.into()));
                assert_eq!(kr.write(secret), Err(NO_KEYRING.into()));
            }
            Ok("locked") => {
                assert_eq!(kr.write(secret), Err(LOCKED.into()));
            }
            Ok("open") => {
                assert_eq!(kr.read(), Ok(None));
                kr.write("an older one").unwrap();
                kr.write(secret).unwrap();
                assert_eq!(kr.read(), Ok(Some(secret.into())));
                kr.delete().unwrap();
                assert_eq!(kr.read(), Ok(None));
                kr.delete().unwrap();
            }
            other => panic!("BQ_KEYRING_CASE is {other:?}"),
        }
        assert!(started.elapsed() < Duration::from_secs(11), "took {:?}", started.elapsed());
    }
}
