//! Platform-independent business logic for the PR monitor.

/// Returns the application name used by the desktop shell and diagnostics.
pub const APPLICATION_NAME: &str = "PR Monitor";

#[cfg(test)]
mod tests {
    use super::APPLICATION_NAME;

    #[test]
    fn exposes_application_name() {
        assert_eq!(APPLICATION_NAME, "PR Monitor");
    }
}
