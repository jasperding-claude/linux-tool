use crate::error::GitHubError;
use std::collections::HashSet;
use url::Url;

pub(crate) const MAX_PAGES: usize = 1000;

#[derive(Clone, Copy)]
pub(crate) enum ListShape {
    Array,
    Object(&'static str),
}

pub(crate) struct PageGuard {
    seen: HashSet<String>,
    count: usize,
}

impl PageGuard {
    pub(crate) fn new() -> Self {
        Self {
            seen: HashSet::new(),
            count: 0,
        }
    }

    pub(crate) fn visit(&mut self, url: &Url) -> Result<(), GitHubError> {
        if self.count >= MAX_PAGES || !self.seen.insert(url.to_string()) {
            return Err(GitHubError::Decode);
        }
        self.count += 1;
        Ok(())
    }
}

pub(crate) fn parse_next_link(value: Option<&str>, base: &Url) -> Result<Option<Url>, GitHubError> {
    let Some(value) = value else { return Ok(None) };
    for part in value.split(',') {
        let Some(end) = part.find('>') else { continue };
        let Some(start) = part.find('<') else {
            continue;
        };
        if part[start + 1..end].is_empty() {
            continue;
        }
        let relation = &part[end + 1..];
        let is_next = relation.split(';').any(|item| {
            let item = item.trim();
            let Some(value) = item.strip_prefix("rel=") else {
                return false;
            };
            value
                .trim_matches('"')
                .split_whitespace()
                .any(|rel| rel == "next")
        });
        if is_next {
            let target = base
                .join(&part[start + 1..end])
                .map_err(|_| GitHubError::Decode)?;
            if target.origin() != base.origin() {
                return Err(GitHubError::Forbidden);
            }
            return Ok(Some(target));
        }
    }
    Ok(None)
}
