//! Parses repositories typed or pasted by the user.

use crate::RepoId;
use std::str::FromStr;
use thiserror::Error;

const MAX_OWNER_LENGTH: usize = 39;
const MAX_NAME_LENGTH: usize = 100;

/// The text does not name a github.com repository.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
#[error("expected owner/repo or https://github.com/owner/repo")]
pub struct InvalidRepo;

impl FromStr for RepoId {
    type Err = InvalidRepo;

    /// Accepts `owner/repo` and `https://github.com/owner/repo`, each with an
    /// optional `.git`. GitHub does not allow names that end in `.git`.
    fn from_str(input: &str) -> Result<Self, InvalidRepo> {
        let input = input.trim();
        let path = match input.split_once("://") {
            Some((scheme, rest)) => {
                let (host, path) = rest.split_once('/').ok_or(InvalidRepo)?;
                if !scheme.eq_ignore_ascii_case("https") || !host.eq_ignore_ascii_case("github.com")
                {
                    return Err(InvalidRepo);
                }
                path.strip_suffix('/').unwrap_or(path)
            }
            None => input,
        };
        let (owner, name) = path.split_once('/').ok_or(InvalidRepo)?;
        let repo = Self::new(owner, name.strip_suffix(".git").unwrap_or(name));
        if repo.is_valid() {
            Ok(repo)
        } else {
            Err(InvalidRepo)
        }
    }
}

impl RepoId {
    /// Whether GitHub could have a repository of this name.
    pub(crate) fn is_valid(&self) -> bool {
        let made_of = |text: &str, max: usize, extra: &[char]| {
            (1..=max).contains(&text.len())
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
        };
        // Managed accounts have an underscore in their login.
        made_of(&self.owner, MAX_OWNER_LENGTH, &['-', '_'])
            && made_of(&self.name, MAX_NAME_LENGTH, &['-', '_', '.'])
            && self.name != "."
            && self.name != ".."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepted_forms() {
        for input in [
            "octo/hello.world",
            "  octo/hello.world\n",
            "octo/hello.world.git",
            "https://github.com/octo/hello.world",
            "https://github.com/octo/hello.world.git",
            "https://github.com/octo/hello.world/",
            "HTTPS://GitHub.com/octo/hello.world",
        ] {
            let repo: RepoId = input.parse().unwrap_or_else(|_| panic!("{input}"));
            assert_eq!((&*repo.owner, &*repo.name), ("octo", "hello.world"));
        }
        assert!("my-org_corp/a_b-c.d".parse::<RepoId>().is_ok());
    }

    #[test]
    fn rejected_forms() {
        for input in [
            "",
            "octo",
            "octo/",
            "/hello",
            "octo/.git",
            "octo/..",
            "octo/hello/",
            "octo/hello/pulls",
            "octo/hel lo",
            "octo/héllo",
            "octo/hello?tab=x",
            "github.com/octo",
            "github.com/octo/hello",
            "http://github.com/octo/hello",
            "https://github.com",
            "https://github.com/octo",
            "https://github.com/octo/hello/pull/1",
            "https://github.com/octo/hello//",
            "https://github.com/octo/hello#readme",
            "https://gitlab.com/octo/hello",
            "https://github.com.evil.test/octo/hello",
            "https://github.com@evil.test/octo/hello",
            "https://user:pass@github.com/octo/hello",
            "https://github.com:8443/octo/hello",
            "git@github.com:octo/hello.git",
            "ssh://git@github.com/octo/hello.git",
        ] {
            assert_eq!(input.parse::<RepoId>(), Err(InvalidRepo), "{input}");
        }
        assert!(format!("{}/x", "a".repeat(40)).parse::<RepoId>().is_err());
        assert!(format!("a/{}", "x".repeat(101)).parse::<RepoId>().is_err());
    }
}
