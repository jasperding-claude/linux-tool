//! Desktop notifications.

use pr_monitor_core::{Notification, NotificationKind};
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

/// Title and body of a desktop notification.
#[derive(Debug, PartialEq, Eq)]
pub struct Text {
    title: String,
    body: String,
}

/// Describes what happened to which pull request.
pub fn text(notification: &Notification) -> Text {
    let event = &notification.event;
    let what = match event.kind {
        NotificationKind::NewPr => "新 PR",
        NotificationKind::CiStarted => "CI 开始",
        NotificationKind::NeedsAttention => "CI 需要处理",
        NotificationKind::CiFailed => "CI 失败",
        NotificationKind::CiPassed => "CI 通过",
    };
    let repo = &notification.repo;
    let body = match event.kind {
        NotificationKind::NewPr => format!("{}（{}）", event.title, event.author),
        _ => event.title.clone(),
    };
    Text {
        title: format!("{what}：{}/{} #{}", repo.owner, repo.name, event.number),
        body,
    }
}

/// Lets the user check that notifications arrive.
pub fn test_text() -> Text {
    Text {
        title: "PR Monitor".into(),
        body: "通知可以正常显示。".into(),
    }
}

pub fn show(tauri: &AppHandle, text: Text) -> tauri_plugin_notification::Result<()> {
    tauri
        .notification()
        .builder()
        .title(text.title)
        .body(as_plain_body(text.body))
        .show()
}

/// Notification servers on Linux may interpret markup in the body.
#[cfg(target_os = "linux")]
fn as_plain_body(body: String) -> String {
    body.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(not(target_os = "linux"))]
fn as_plain_body(body: String) -> String {
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use pr_monitor_core::{NotificationEvent, RepoId};

    fn text_of(kind: NotificationKind) -> (String, String) {
        let Text { title, body } = text(&Notification {
            repo: RepoId::new("octo", "hello"),
            event: NotificationEvent {
                kind,
                number: 7,
                title: "Fix <b>login</b>".into(),
                author: "alice".into(),
            },
        });
        (title, body)
    }

    #[test]
    fn every_kind_names_the_event_and_the_pull_request() {
        for (kind, what) in [
            (NotificationKind::CiStarted, "CI 开始"),
            (NotificationKind::NeedsAttention, "CI 需要处理"),
            (NotificationKind::CiFailed, "CI 失败"),
            (NotificationKind::CiPassed, "CI 通过"),
        ] {
            let (title, body) = text_of(kind);
            assert_eq!(title, format!("{what}：octo/hello #7"));
            assert_eq!(body, "Fix <b>login</b>");
        }
        let (title, body) = text_of(NotificationKind::NewPr);
        assert_eq!(title, "新 PR：octo/hello #7");
        assert_eq!(body, "Fix <b>login</b>（alice）");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn markup_is_shown_literally_on_linux() {
        assert_eq!(
            as_plain_body("<b>a & b</b>".into()),
            "&lt;b&gt;a &amp; b&lt;/b&gt;"
        );
    }
}
