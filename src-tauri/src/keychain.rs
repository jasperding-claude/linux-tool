//! Keeps the GitHub token in the system credential store.

use keyring::{Entry, Error};
use pr_monitor_core::{Token, TokenStore, TokenStoreError};

const ACCOUNT: &str = "github-token";

/// The macOS keychain, or the equivalent on other systems.
pub struct Keychain {
    service: String,
}

impl Keychain {
    /// Uses entries that belong to the given application identifier.
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self) -> Result<Entry, TokenStoreError> {
        Entry::new(&self.service, ACCOUNT).map_err(classify)
    }
}

impl TokenStore for Keychain {
    fn load(&self) -> Result<Option<Token>, TokenStoreError> {
        found(self.entry()?.get_password()).map(|token| token.map(Token::new))
    }

    fn save(&self, token: &Token) -> Result<(), TokenStoreError> {
        self.entry()?.set_password(token.expose()).map_err(classify)
    }

    fn delete(&self) -> Result<(), TokenStoreError> {
        found(self.entry()?.delete_credential()).map(|_| ())
    }
}

/// Turns a missing entry into `None`.
fn found<T>(result: keyring::Result<T>) -> Result<Option<T>, TokenStoreError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::NoEntry) => Ok(None),
        Err(error) => Err(classify(error)),
    }
}

/// Drops the details, which can include the stored secret.
fn classify(error: Error) -> TokenStoreError {
    match error {
        Error::NoStorageAccess(_) | Error::NoDefaultStore => TokenStoreError::Unavailable,
        _ => TokenStoreError::Failed,
    }
}

// The real credential store is not touched by automated tests.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_entry_is_not_an_error() {
        assert_eq!(found::<()>(Err(Error::NoEntry)), Ok(None));
        assert_eq!(found(Ok(1)), Ok(Some(1)));
    }

    #[test]
    fn errors_never_carry_the_secret() {
        let error = classify(Error::BadEncoding(b"hunter2".to_vec()));
        assert_eq!(error, TokenStoreError::Failed);
        assert_eq!(
            classify(Error::NoStorageAccess("locked".into())),
            TokenStoreError::Unavailable
        );
        assert_eq!(
            classify(Error::NoDefaultStore),
            TokenStoreError::Unavailable
        );
    }
}
