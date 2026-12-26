//! Desktop notifications.

use pr_monitor_core::machines::{Problem, Raised};
use pr_monitor_core::{Notification, NotificationKind};
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

/// Title and body of a desktop notification.
#[derive(Debug, PartialEq, Eq)]
pub struct Text {
    title: String,
    body: String,
}

/// Describes a pull request or workflow result.
pub fn text(notification: &Notification) -> Text {
    let (repo, event) = match notification {
        Notification::Pr { repo, event } => (repo, event),
        Notification::Action { repo, passed, body } => {
            let result = if *passed { "通过" } else { "失败" };
            return Text {
                title: format!("Action {result}：{}/{}", repo.owner, repo.name),
                body: body.clone(),
            };
        }
    };
    let what = match event.kind {
        NotificationKind::NewPr => "新 PR",
        NotificationKind::CiStarted => "CI 开始",
        NotificationKind::NeedsAttention => "CI 需要处理",
        NotificationKind::CiFailed => "CI 失败",
        NotificationKind::CiPassed => "CI 通过",
    };
    let body = match event.kind {
        NotificationKind::NewPr => format!("{}（{}）", event.title, event.author),
        _ => event.title.clone(),
    };
    Text {
        title: format!("{what}：{}/{} #{}", repo.owner, repo.name, event.number),
        body,
    }
}

/// Describes what is wrong with which machine.
pub fn alert_text(raised: &Raised) -> Text {
    let percent = raised.percent.unwrap_or_default();
    let (what, body) = match &raised.problem {
        Problem::DiskFull { mount } => ("磁盘将满", format!("{mount} 已用 {percent}%")),
        Problem::MemoryLow => ("内存不足", format!("已用 {percent}%，持续超过 2 分钟")),
        Problem::RunnerStopped { directory, name } => (
            "runner 已停止",
            name.as_ref().unwrap_or(directory).to_owned(),
        ),
        Problem::Offline => ("机器失联", "已断开超过 5 分钟".into()),
    };
    Text {
        title: format!("{what}：{}", raised.machine),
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
        let Text { title, body } = text(&Notification::Pr {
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

    #[test]
    fn action_text_preserves_plain_body_and_names_result() {
        for (passed, label) in [(true, "通过"), (false, "失败")] {
            let body = "CI · main · <b>fix</b>".to_owned();
            let message = text(&Notification::Action {
                repo: RepoId::new("o", "r"),
                passed,
                body: body.clone(),
            });
            assert_eq!(message.title, format!("Action {label}：o/r"));
            assert_eq!(message.body, body);
        }
    }

    #[test]
    fn alerts_name_the_machine_and_the_problem() {
        let runner = |name: Option<&str>| Problem::RunnerStopped {
            directory: "/ci".into(),
            name: name.map(Into::into),
        };
        for (problem, percent, title, body) in [
            (
                Problem::DiskFull { mount: "/".into() },
                Some(92),
                "磁盘将满：CI",
                "/ 已用 92%",
            ),
            (
                Problem::MemoryLow,
                Some(97),
                "内存不足：CI",
                "已用 97%，持续超过 2 分钟",
            ),
            (runner(Some("one")), None, "runner 已停止：CI", "one"),
            (runner(None), None, "runner 已停止：CI", "/ci"),
            (Problem::Offline, None, "机器失联：CI", "已断开超过 5 分钟"),
        ] {
            let text = alert_text(&Raised {
                machine: "CI".into(),
                problem,
                percent,
            });
            assert_eq!((text.title.as_str(), text.body.as_str()), (title, body));
        }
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
