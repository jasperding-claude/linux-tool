//! Where the GitHub token is kept between runs.

use crate::Token;
use serde::Serialize;
use std::sync::{Mutex, PoisonError};
use thiserror::Error;

/// Why the token could not be stored or read.
///
/// Carries no details, because backend errors can contain the secret itself.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenStoreError {
    /// The store is missing, locked, or the user denied access.
    #[error("credential store is not accessible")]
    Unavailable,
    /// The store works, but the operation failed.
    #[error("credential store operation failed")]
    Failed,
}

/// Secure storage for one token.
///
/// Operations may block, for example while the system asks for permission.
pub trait TokenStore: Send + Sync + 'static {
    /// Reads the token, or `None` if there is none.
    fn load(&self) -> Result<Option<Token>, TokenStoreError>;
    /// Stores the token, replacing any previous one.
    fn save(&self, token: &Token) -> Result<(), TokenStoreError>;
    /// Removes the token. Succeeds if there is none.
    fn delete(&self) -> Result<(), TokenStoreError>;
}

/// Keeps the token in memory only. Meant for tests.
#[derive(Default)]
pub struct MemoryTokenStore(Mutex<Option<Token>>);

impl TokenStore for MemoryTokenStore {
    fn load(&self) -> Result<Option<Token>, TokenStoreError> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }

    fn save(&self, token: &Token) -> Result<(), TokenStoreError> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(token.clone());
        Ok(())
    }

    fn delete(&self) -> Result<(), TokenStoreError> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_replaces_and_deletes() {
        let store = MemoryTokenStore::default();
        assert_eq!(store.load(), Ok(None));
        store.save(&Token::new("one")).unwrap();
        store.save(&Token::new("two")).unwrap();
        assert_eq!(store.load(), Ok(Some(Token::new("two"))));
        store.delete().unwrap();
        store.delete().unwrap();
        assert_eq!(store.load(), Ok(None));
    }
}
