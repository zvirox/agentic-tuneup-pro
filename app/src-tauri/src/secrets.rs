//! Secret storage for agent provider credentials.
//!
//! API keys live in the Linux Secret Service (GNOME Keyring / KDE Wallet), not
//! in the app's SQLite database and not in plain-text config. A key is written
//! once when the user saves the provider settings and read back only when the
//! agent actually calls that provider.

use atp_core::{CoreError, ErrorKind};

#[cfg(not(test))]
const SERVICE: &str = "agentic-tuneup-pro";
/// Provider identifiers accepted by the keyring.
const PROVIDERS: [&str; 3] = ["ollama", "claude", "openai"];

#[cfg(not(test))]
type ProviderEntry = keyring::Entry;
#[cfg(test)]
type ProviderEntry = std::rc::Rc<keyring::Entry>;

fn entry_for(provider: &str) -> Result<ProviderEntry, CoreError> {
    if !PROVIDERS.contains(&provider) {
        return Err(CoreError::new(
            ErrorKind::Ipc,
            "secrets.unknown_provider",
            false,
            format!("No credential store is configured for provider '{provider}'."),
            None,
        ));
    }

    #[cfg(not(test))]
    let entry = keyring::Entry::new(SERVICE, provider);
    #[cfg(test)]
    let entry = tests::test_entry(provider);
    entry.map_err(|e| {
        CoreError::new(
            ErrorKind::Ipc,
            "secrets.unavailable",
            false,
            format!("Linux Secret Service is unavailable: {e}"),
            None,
        )
    })
}

/// Stores a provider API key in the Secret Service.
pub fn store_api_key(provider: &str, api_key: &str) -> Result<(), CoreError> {
    let entry = entry_for(provider)?;
    entry.set_password(api_key).map_err(|e| {
        CoreError::new(
            ErrorKind::Ipc,
            "secrets.write_failed",
            false,
            format!("Could not store the {provider} API key in the Secret Service: {e}"),
            None,
        )
    })
}

/// Reads a provider API key back out of the Secret Service.
///
/// Returns `None` when no key was stored, which is the normal state for the
/// local providers, and errors are reported only when the store itself fails.
pub fn read_api_key(provider: &str) -> Result<Option<String>, CoreError> {
    let entry = entry_for(provider)?;
    match entry.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(CoreError::new(
            ErrorKind::Ipc,
            "secrets.read_failed",
            false,
            format!("Could not read the {provider} API key from the Secret Service: {e}"),
            None,
        )),
    }
}

/// True when a key is stored for this provider.
pub fn has_api_key(provider: &str) -> bool {
    match entry_for(provider) {
        Ok(entry) => entry.get_password().is_ok(),
        Err(_) => false,
    }
}

/// Removes a stored key, used when the user clears provider settings.
pub fn delete_api_key(provider: &str) -> Result<(), CoreError> {
    let entry = entry_for(provider)?;
    match entry.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(CoreError::new(
            ErrorKind::Ipc,
            "secrets.delete_failed",
            false,
            format!("Could not remove the {provider} API key from the Secret Service: {e}"),
            None,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each mock entry owns its password. Reuse it across calls within a
    // test, without opening or changing the desktop user's keyring.
    pub(super) fn test_entry(provider: &str) -> keyring::Result<ProviderEntry> {
        if std::env::var_os("ATP_TEST_PRIVATE_SECRET_SERVICE").is_some() {
            let service = format!("agentic-tuneup-pro.tests.{}", std::process::id());
            return keyring::Entry::new(&service, provider).map(ProviderEntry::new);
        }
        thread_local! {
            static ENTRIES: [ProviderEntry; PROVIDERS.len()] = PROVIDERS.map(|_| {
                ProviderEntry::new(keyring::Entry::new_with_credential(
                    Box::<keyring::mock::MockCredential>::default(),
                ))
            });
        }
        let index = PROVIDERS.iter().position(|p| *p == provider).unwrap();
        Ok(ENTRIES.with(|entries| entries[index].clone()))
    }

    #[test]
    fn test_unknown_provider_has_no_entry() {
        assert!(entry_for("grok").is_err());
        assert!(entry_for("").is_err());
    }

    #[test]
    fn test_provider_ids_are_recognised() {
        for provider in PROVIDERS {
            assert!(entry_for(provider).is_ok());
        }
    }

    #[test]
    fn test_store_and_read_round_trip() {
        assert_eq!(read_api_key("claude").unwrap(), None);
        store_api_key("claude", "test-key-do-not-use").unwrap();
        assert!(has_api_key("claude"));
        assert_eq!(
            read_api_key("claude").unwrap(),
            Some("test-key-do-not-use".to_string())
        );
        delete_api_key("claude").unwrap();
        assert!(!has_api_key("claude"));
    }
}
