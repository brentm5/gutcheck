//! Finding the API key (environment, then the Keychain) and storing it.
//! See `docs/configuration.md`.

use std::env;
use std::ffi::OsString;

use keyring_core::Entry;

use crate::error::Error;

/// The environment variable that holds the API key.
pub const API_KEY_VAR: &str = "TYPESAFE_API_KEY";

/// The Keychain item: a generic password, one per user, not tied to `base_url`.
const SERVICE: &str = "gutcheck";
const ACCOUNT: &str = "api-key";

/// Where the API key was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    Env,
    Keychain,
}

impl KeySource {
    /// The word `auth status` prints.
    pub fn as_str(self) -> &'static str {
        match self {
            KeySource::Env => "env",
            KeySource::Keychain => "keychain",
        }
    }
}

/// The Keychain item that holds the API key. Creating one doesn't touch the
/// Keychain; reading, writing and deleting do.
pub struct KeyStore {
    /// `None` where there is no secure store, which reads as "no key".
    entry: Option<Entry>,
}

impl KeyStore {
    /// The platform's secure store: the user's login Keychain on macOS.
    #[cfg(target_os = "macos")]
    pub fn system() -> Result<Self, Error> {
        let store: std::sync::Arc<keyring_core::api::CredentialStore> =
            apple_native_keyring_store::keychain::Store::new().map_err(keychain_error)?;
        Self::in_store(&store)
    }

    /// Where there is no secure store, no key is ever found there.
    #[cfg(not(target_os = "macos"))]
    pub fn system() -> Result<Self, Error> {
        Ok(Self { entry: None })
    }

    /// The item in `store`. Tests pass `keyring_core::mock`'s store.
    pub fn in_store(
        store: &std::sync::Arc<keyring_core::api::CredentialStore>,
    ) -> Result<Self, Error> {
        let entry = Entry::new_in_store(store, SERVICE, ACCOUNT).map_err(keychain_error)?;
        Ok(Self { entry: Some(entry) })
    }

    /// The stored key. A missing item is `None`; any other failure is an error.
    fn get(&self) -> Result<Option<String>, Error> {
        let Some(entry) = &self.entry else {
            return Ok(None);
        };
        match entry.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(read_error(error)),
        }
    }

    /// Stores `key`, replacing any key already stored. The key is trimmed, and
    /// an empty or malformed one is a usage error that stores nothing.
    pub fn login(&self, key: &str) -> Result<(), Error> {
        let key = key.trim();
        if key.is_empty() {
            return Err(Error::Usage("the API key is empty".to_owned()));
        }
        if key.chars().any(char::is_control) {
            return Err(Error::Usage(
                "the API key contains invalid characters".to_owned(),
            ));
        }
        let entry = self.supported()?;
        entry.set_password(key).map_err(|error| {
            Error::Keychain(format!(
                "could not store the API key in the Keychain: {error}"
            ))
        })
    }

    /// Deletes the stored key. Succeeds when there is none.
    pub fn logout(&self) -> Result<(), Error> {
        let entry = self.supported()?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(Error::Keychain(format!(
                "could not remove the API key from the Keychain: {error}"
            ))),
        }
    }

    fn supported(&self) -> Result<&Entry, Error> {
        self.entry.as_ref().ok_or_else(|| {
            Error::Usage("the Keychain is only supported on macOS; set TYPESAFE_API_KEY".to_owned())
        })
    }
}

fn keychain_error(error: keyring_core::Error) -> Error {
    Error::Keychain(format!("could not use the Keychain: {error}"))
}

fn read_error(error: keyring_core::Error) -> Error {
    Error::Keychain(format!(
        "could not read the API key from the Keychain: {error}"
    ))
}

/// Finds the API key: `TYPESAFE_API_KEY` if it isn't empty, otherwise the
/// Keychain. The Keychain isn't touched when the variable has a key.
pub fn resolve_api_key() -> Result<(String, KeySource), Error> {
    resolve(env::var_os(API_KEY_VAR), KeyStore::system)
}

/// [`resolve_api_key`] with the variable's value and the store given.
pub fn resolve(
    env_value: Option<OsString>,
    store: impl FnOnce() -> Result<KeyStore, Error>,
) -> Result<(String, KeySource), Error> {
    match find(env_value, store)? {
        Some(found) => Ok(found),
        None => Err(Error::Usage(missing_key_message())),
    }
}

/// Like [`resolve`], but no key anywhere is `None` rather than an error.
pub fn find(
    env_value: Option<OsString>,
    store: impl FnOnce() -> Result<KeyStore, Error>,
) -> Result<Option<(String, KeySource)>, Error> {
    match env_value.map(OsString::into_string) {
        Some(Ok(key)) if !key.is_empty() => return Ok(Some((key, KeySource::Env))),
        Some(Err(_)) => {
            return Err(Error::Usage(format!(
                "{API_KEY_VAR} contains invalid characters"
            )));
        }
        Some(Ok(_)) | None => {}
    }
    Ok(store()?.get()?.map(|key| (key, KeySource::Keychain)))
}

#[cfg(target_os = "macos")]
fn missing_key_message() -> String {
    format!("no API key: set {API_KEY_VAR} or run `gutcheck auth login`")
}

#[cfg(not(target_os = "macos"))]
fn missing_key_message() -> String {
    format!("no API key: set {API_KEY_VAR}")
}

/// Whether the API said the key is no good (`401` or `403`), as opposed to the
/// check failing for another reason.
pub fn is_rejection(error: &Error) -> bool {
    matches!(error, Error::Rejected { details, .. } if matches!(details.status, 401 | 403))
}

/// The one `auth status` line and whether the key is valid, given where the key
/// came from and the outcome of checking it. See `docs/cli-interface.md`.
///
/// A rejected key (`401`, `403`) is `valid: no`. Any other failed check, such
/// as a network error, says `unknown`: the key may be fine.
pub fn status_line(source: KeySource, check: &Result<(), Error>) -> (String, bool) {
    let source = source.as_str();
    match check {
        Ok(()) => (format!("source: {source}, valid: yes"), true),
        Err(error @ Error::Rejected { details, .. }) if is_rejection(error) => (
            format!("source: {source}, valid: no ({})", details.status),
            false,
        ),
        Err(_) => (format!("source: {source}, valid: unknown"), false),
    }
}

/// The `auth status` line when there is no key.
pub const STATUS_NO_KEY: &str = "source: none";

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use keyring_core::api::CredentialStore;
    use keyring_core::mock;

    use super::*;
    use crate::error::HttpDetails;

    fn store() -> (Arc<CredentialStore>, impl Fn() -> Result<KeyStore, Error>) {
        let mock: Arc<CredentialStore> = mock::Store::new().unwrap();
        let again = mock.clone();
        (mock, move || KeyStore::in_store(&again))
    }

    fn os(value: &str) -> Option<OsString> {
        Some(OsString::from(value))
    }

    fn keychain(store: &Arc<CredentialStore>) -> KeyStore {
        KeyStore::in_store(store).unwrap()
    }

    fn fail_next(store: &KeyStore) {
        let entry = store.entry.as_ref().unwrap();
        let cred = entry.as_any().downcast_ref::<mock::Cred>().unwrap();
        cred.set_error(keyring_core::Error::NoStorageAccess("locked".into()));
    }

    #[test]
    fn the_variable_wins_over_a_stored_key() {
        let (mock, open) = store();
        keychain(&mock).login("stored").unwrap();
        assert_eq!(
            resolve(os("from-env"), open).unwrap(),
            ("from-env".to_owned(), KeySource::Env)
        );
    }

    #[test]
    fn the_keychain_is_not_opened_when_the_variable_has_a_key() {
        let found = resolve(os("from-env"), || panic!("opened the Keychain")).unwrap();
        assert_eq!(found.1, KeySource::Env);
    }

    #[test]
    fn an_empty_or_missing_variable_falls_through_to_the_keychain() {
        let (mock, open) = store();
        keychain(&mock).login("stored").unwrap();
        for value in [os(""), None] {
            assert_eq!(
                resolve(value, &open).unwrap(),
                ("stored".to_owned(), KeySource::Keychain)
            );
        }
    }

    #[test]
    fn no_key_anywhere_is_a_usage_error_naming_the_ways() {
        let (_mock, open) = store();
        let Err(Error::Usage(message)) = resolve(os(""), open) else {
            panic!("expected a usage error");
        };
        assert!(message.starts_with("no API key: set TYPESAFE_API_KEY"));
        #[cfg(target_os = "macos")]
        assert!(message.contains("gutcheck auth login"));
    }

    #[cfg(unix)]
    #[test]
    fn a_variable_that_is_not_unicode_is_an_error() {
        use std::os::unix::ffi::OsStringExt;
        let (mock, open) = store();
        keychain(&mock).login("stored").unwrap();
        let bad = Some(OsString::from_vec(vec![0xff, 0xfe]));
        let Err(Error::Usage(message)) = resolve(bad, open) else {
            panic!("expected a usage error");
        };
        assert_eq!(message, "TYPESAFE_API_KEY contains invalid characters");
    }

    #[test]
    fn a_keychain_failure_other_than_no_item_is_reported() {
        let (mock, open) = store();
        let keychain = keychain(&mock);
        keychain.login("stored").unwrap();
        fail_next(&keychain);
        let Err(Error::Keychain(message)) = resolve(None, open) else {
            panic!("expected a Keychain error");
        };
        assert!(message.starts_with("could not read the API key from the Keychain:"));
        assert!(message.contains("locked"));
        assert!(!message.contains("stored"));
    }

    #[test]
    fn login_trims_the_key_and_replaces_an_old_one() {
        let (mock, _) = store();
        let keychain = keychain(&mock);
        keychain.login("  first\n").unwrap();
        assert_eq!(keychain.get().unwrap().as_deref(), Some("first"));
        keychain.login("second").unwrap();
        assert_eq!(keychain.get().unwrap().as_deref(), Some("second"));
    }

    #[test]
    fn login_rejects_an_empty_or_malformed_key_and_stores_nothing() {
        let (mock, _) = store();
        let keychain = keychain(&mock);
        keychain.login("old").unwrap();
        for key in ["", "  \n", "a\u{0}b", "two\nlines"] {
            assert!(
                matches!(keychain.login(key), Err(Error::Usage(_))),
                "{key:?}"
            );
        }
        assert_eq!(keychain.get().unwrap().as_deref(), Some("old"));
    }

    #[test]
    fn logout_deletes_the_key_and_succeeds_when_there_is_none() {
        let (mock, _) = store();
        let keychain = keychain(&mock);
        keychain.logout().unwrap();
        keychain.login("key").unwrap();
        keychain.logout().unwrap();
        assert_eq!(keychain.get().unwrap(), None);
        keychain.logout().unwrap();
    }

    #[test]
    fn logout_reports_a_keychain_failure() {
        let (mock, _) = store();
        let keychain = keychain(&mock);
        keychain.login("key").unwrap();
        fail_next(&keychain);
        assert!(matches!(keychain.logout(), Err(Error::Keychain(_))));
    }

    fn rejected(status: u16) -> Error {
        Error::Rejected {
            message: "rejected".to_owned(),
            details: HttpDetails {
                status,
                body: String::new(),
            },
        }
    }

    #[test]
    fn status_lines() {
        let timeout = Error::Timeout(std::time::Duration::from_secs(1));
        let temporary = Error::Temporary {
            message: "down".to_owned(),
            details: None,
        };
        let cases = [
            (KeySource::Env, Ok(()), "source: env, valid: yes", true),
            (
                KeySource::Keychain,
                Ok(()),
                "source: keychain, valid: yes",
                true,
            ),
            (
                KeySource::Keychain,
                Err(rejected(401)),
                "source: keychain, valid: no (401)",
                false,
            ),
            (
                KeySource::Env,
                Err(rejected(403)),
                "source: env, valid: no (403)",
                false,
            ),
            (
                KeySource::Env,
                Err(rejected(422)),
                "source: env, valid: unknown",
                false,
            ),
            (
                KeySource::Env,
                Err(temporary),
                "source: env, valid: unknown",
                false,
            ),
            (
                KeySource::Env,
                Err(timeout),
                "source: env, valid: unknown",
                false,
            ),
        ];
        for (source, check, line, valid) in cases {
            assert_eq!(status_line(source, &check), (line.to_owned(), valid));
        }
    }

    #[test]
    fn find_reports_no_key_as_none() {
        let (_mock, open) = store();
        assert!(find(None, open).unwrap().is_none());
    }
}
