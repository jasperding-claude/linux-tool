//! Access to `/proc` and `/sys`.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// The directory that holds `proc` and `sys`. Tests use a prepared one.
#[derive(Debug, Clone)]
pub struct Root(PathBuf);

impl Default for Root {
    fn default() -> Self {
        Self::new("/")
    }
}

impl Root {
    /// Uses another directory in place of `/`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    /// Resolves a path given without a leading slash.
    pub(crate) fn path(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.0.join(relative)
    }

    /// Reads a file that may contain anything.
    pub(crate) fn bytes(&self, relative: &str) -> Option<Vec<u8>> {
        fs::read(self.path(relative)).ok()
    }

    /// Reads a text file. Bytes that are not UTF-8 are replaced.
    pub(crate) fn text(&self, relative: &str) -> Option<String> {
        self.bytes(relative)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }
}
