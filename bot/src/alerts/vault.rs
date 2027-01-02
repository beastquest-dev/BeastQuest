//! Where the webhook address is kept between launches: the Mac's Keychain or the Linux desktop's
//! keyring, and nowhere else. Other systems have no store here, so there it lasts until the app quits.

/// One secret. The errors are in our own words and never hold it.
pub trait Vault: Send + Sync {
    /// Whether it is still there after the app quits.
    fn lasts(&self) -> bool;
    fn read(&self) -> Result<Option<String>, String>;
    fn write(&self, secret: &str) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
}

/// What the owner calls this system's store.
pub const STORE: &str = if cfg!(target_os = "linux") { "Keyring" } else { "Keychain" };

/// This system's store for Discord alerts.
pub fn system_vault() -> Box<dyn Vault> {
    named_vault(
        "BeastQuest Discord alerts",
        "webhook",
        "discord-alerts",
    )
}

/// This system's store for the saved-accounts master key (macOS Keychain or Linux Secret Service).
pub fn accounts_key_vault() -> Box<dyn Vault> {
    named_vault(
        "BeastQuest Saved Accounts",
        "master-key",
        "saved-accounts-key",
    )
}

/// A named secret in this system's store.
pub fn named_vault(service: &'static str, account: &'static str, purpose: &'static str) -> Box<dyn Vault> {
    let _ = (service, account, purpose);
    // A unit test must never touch the owner's Keychain or keyring.
    #[cfg(all(target_os = "macos", not(test)))]
    return Box::new(Keychain { service, account });
    #[cfg(all(target_os = "linux", not(test)))]
    return Box::new(keyring::Keyring { label: service, purpose });
    #[cfg(not(all(any(target_os = "macos", target_os = "linux"), not(test))))]
    Box::new(Session)
}

/// Keeps nothing: the address is only in the running app.
pub struct Session;

impl Vault for Session {
    fn lasts(&self) -> bool {
        false
    }
    fn read(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn write(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[path = "vault_keyring.rs"]
mod keyring;

#[cfg(all(target_os = "macos", not(test)))]
struct Keychain {
    service: &'static str,
    account: &'static str,
}

#[cfg(all(target_os = "macos", not(test)))]
mod keychain {
    use security_framework::base::Error;
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    /// `errSecItemNotFound`.
    const NOT_THERE: i32 = -25300;

    /// The number only: enough to look up, and it can hold nothing else.
    fn why(e: Error) -> String {
        format!("the Keychain said no (code {})", e.code())
    }

    impl super::Vault for super::Keychain {
        fn lasts(&self) -> bool {
            true
        }

        fn read(&self) -> Result<Option<String>, String> {
            match get_generic_password(self.service, self.account) {
                Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
                Err(e) if e.code() == NOT_THERE => Ok(None),
                Err(e) => Err(why(e)),
            }
        }

        fn write(&self, secret: &str) -> Result<(), String> {
            set_generic_password(self.service, self.account, secret.as_bytes()).map_err(why)
        }

        fn delete(&self) -> Result<(), String> {
            match delete_generic_password(self.service, self.account) {
                Err(e) if e.code() != NOT_THERE => Err(why(e)),
                _ => Ok(()),
            }
        }
    }
}
