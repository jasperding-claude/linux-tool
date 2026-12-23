//! Decides which links may leave the application.

use url::Url;

/// Returns the link in normal form if it leads to a page on github.com.
pub fn github_link(link: &str) -> Option<String> {
    let url = Url::parse(link).ok()?;
    let allowed = url.scheme() == "https"
        && url.host_str() == Some("github.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    allowed.then(|| url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_pages_are_allowed() {
        for link in [
            "https://github.com/octo/hello/pull/1",
            "https://github.com/octo/hello/actions/runs/5/job/50?pr=1#step:2:3",
        ] {
            assert_eq!(github_link(link).as_deref(), Some(link));
        }
    }

    /// The browser gets what was checked, not another reading of the input.
    #[test]
    fn ambiguous_links_are_normalized() {
        assert_eq!(
            github_link("https://GitHub.com\\@evil.test/").as_deref(),
            Some("https://github.com/@evil.test/")
        );
    }

    #[test]
    fn everything_else_is_refused() {
        for link in [
            "",
            "octo/hello",
            "http://github.com/octo/hello",
            "https://github.com.evil.test/octo",
            "https://evil.test/github.com/",
            "https://github.com@evil.test/",
            "https://user@github.com/",
            "https://:pass@github.com/",
            "https://github.com:8443/",
            "https://gist.github.com/x",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "x-apple.systempreferences:com.apple.preference",
            "--help",
        ] {
            assert_eq!(github_link(link), None, "{link}");
        }
    }
}
