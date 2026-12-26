//! The menu bar icon and its menu.

use crate::show_main_window;
use pr_monitor_core::{App, AppState, AuthView, Status};
use std::{collections::HashMap, sync::Mutex};
use tauri::{
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{TrayIcon, TrayIconBuilder},
    AppHandle, Manager, Wry,
};

/// The icon to show. Each has its own shape, because macOS draws it in one colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Icon {
    Idle,
    Passed,
    Running,
    Attention,
    Failed,
}

/// Everything that depends on the state.
#[derive(Debug, Clone, PartialEq, Eq)]
struct View {
    icon: Icon,
    summary: String,
}

impl View {
    fn new(state: &AppState) -> Self {
        let attention = |summary: &str| Self {
            icon: Icon::Attention,
            summary: summary.into(),
        };
        let idle = |summary: &str| Self {
            icon: Icon::Idle,
            summary: summary.into(),
        };
        if state.starting {
            return idle("正在启动");
        }
        match &state.monitor.auth {
            AuthView::Missing => return attention("需要设置 GitHub Token"),
            AuthView::Invalid => return attention("GitHub Token 无效或已过期"),
            AuthView::Verifying { error: None } => return idle("正在验证 GitHub Token"),
            AuthView::Verifying { error: Some(_) } => return idle("暂时无法连接 GitHub"),
            AuthView::Valid { .. } => {}
        }

        let count = |wanted: &[Status]| {
            state
                .monitor
                .repos
                .iter()
                .flat_map(|repo| &repo.prs)
                .filter(|pr| pr.loaded && wanted.contains(&pr.status))
                .count()
        };
        let mut summary = format!(
            "进行中 {}，失败 {}",
            count(&[Status::Running, Status::Queued]),
            count(&[Status::Failed])
        );
        let attention = count(&[Status::NeedsAttention]);
        if attention > 0 {
            summary += &format!("，需要处理 {attention}");
        }
        if state.monitor.repos.iter().any(|repo| repo.error.is_some()) {
            summary += "（数据可能已过期）";
        }
        Self {
            icon: match state.monitor.overall {
                Status::Failed => Icon::Failed,
                Status::NeedsAttention => Icon::Attention,
                Status::Running | Status::Queued => Icon::Running,
                Status::Passed => Icon::Passed,
                Status::NoChecks | Status::Cancelled | Status::Unknown => Icon::Idle,
            },
            summary,
        }
    }
}

impl Icon {
    fn image(self) -> tauri::Result<Image<'static>> {
        let (bytes, colour): (&[u8], [u8; 3]) = match self {
            Self::Idle => (include_bytes!("../icons/tray/idle.png"), [139, 148, 158]),
            Self::Passed => (include_bytes!("../icons/tray/passed.png"), [46, 160, 67]),
            Self::Running => (include_bytes!("../icons/tray/running.png"), [47, 129, 247]),
            Self::Attention => (
                include_bytes!("../icons/tray/attention.png"),
                [210, 153, 34],
            ),
            Self::Failed => (include_bytes!("../icons/tray/failed.png"), [229, 72, 77]),
        };
        let image = Image::from_bytes(bytes)?;
        if cfg!(target_os = "macos") {
            // The system picks the colour that suits the menu bar.
            return Ok(image);
        }
        let mut rgba = image.rgba().to_vec();
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel[..3].copy_from_slice(&colour);
        }
        Ok(Image::new_owned(rgba, image.width(), image.height()))
    }
}

#[derive(Default)]
struct MachineRow {
    online: HashMap<String, bool>,
    alerts: usize,
    shown: Option<String>,
}

impl MachineRow {
    fn change(&mut self, id: String, online: Option<bool>) -> Option<String> {
        if let Some(value) = online {
            self.online.insert(id, value);
        } else {
            self.online.remove(&id);
        }
        self.text()
    }

    fn text(&self) -> Option<String> {
        let total = self.online.len();
        let connected = self.online.values().filter(|&&v| v).count();
        let mut text = format!("机器：{connected} 台在线，{} 台离线", total - connected);
        if self.alerts > 0 {
            text += &format!("，{} 项告警", self.alerts);
        }
        (total > 0).then_some(text)
    }
}

/// The icon in the menu bar.
pub struct Tray {
    icon: TrayIcon<Wry>,
    summary: MenuItem<Wry>,
    shown: Mutex<View>,
    menu: Menu<Wry>,
    machines: MenuItem<Wry>,
    row: Mutex<MachineRow>,
}

impl Tray {
    /// Creates the shared PR and machine menu.
    pub fn new(tauri: &AppHandle, state: &AppState) -> tauri::Result<Self> {
        let view = View::new(state);
        let summary = MenuItem::with_id(tauri, "summary", &view.summary, false, None::<&str>)?;
        let menu = Menu::with_items(
            tauri,
            &[
                &summary,
                &PredefinedMenuItem::separator(tauri)?,
                &MenuItem::with_id(tauri, "open", "打开主窗口", true, None::<&str>)?,
                &MenuItem::with_id(tauri, "refresh", "立即刷新", true, None::<&str>)?,
                &PredefinedMenuItem::separator(tauri)?,
                &MenuItem::with_id(tauri, "quit", "退出 PR Monitor", true, None::<&str>)?,
            ],
        )?;
        let icon = TrayIconBuilder::with_id("main")
            .icon_templated(view.icon.image()?)
            .tooltip(tooltip(&view))
            .menu(&menu)
            .on_menu_event(|tauri, event| match event.id().as_ref() {
                "open" => show_main_window(tauri),
                "refresh" => tauri.state::<App>().refresh(),
                "quit" => tauri.exit(0),
                _ => {}
            })
            .build(tauri)?;
        Ok(Self {
            icon,
            summary,
            shown: Mutex::new(view),
            menu,
            machines: MenuItem::with_id(tauri, "machines", "", false, None::<&str>)?,
            row: Mutex::default(),
        })
    }

    /// Updates just the machine row, leaving the PR icon alone.
    pub fn machine(&self, id: String, online: Option<bool>) -> tauri::Result<()> {
        let mut row = self
            .row
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = row.change(id, online);
        self.show_row(&mut row, next)
    }

    /// Shows how many problems are unresolved. The icon stands for pull requests only.
    pub fn alerts(&self, count: usize) -> tauri::Result<()> {
        let mut row = self
            .row
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        row.alerts = count;
        let next = row.text();
        self.show_row(&mut row, next)
    }

    fn show_row(&self, row: &mut MachineRow, next: Option<String>) -> tauri::Result<()> {
        if row.shown == next {
            return Ok(());
        }
        if let Some(text) = &next {
            self.machines.set_text(text)?;
            if row.shown.is_none() {
                self.menu.insert(&self.machines, 1)?;
            }
        } else {
            self.menu.remove(&self.machines)?;
        }
        row.shown = next;
        Ok(())
    }

    /// Shows the new state, if it looks any different.
    pub fn update(&self, state: &AppState) -> tauri::Result<()> {
        let view = View::new(state);
        let mut shown = self
            .shown
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *shown == view {
            return Ok(());
        }
        if shown.icon != view.icon {
            self.icon.set_icon_templated(Some(view.icon.image()?))?;
        }
        self.summary.set_text(&view.summary)?;
        self.icon.set_tooltip(Some(tooltip(&view)))?;
        *shown = view;
        Ok(())
    }
}

fn tooltip(view: &View) -> String {
    format!("PR Monitor：{}", view.summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pr_monitor_core::{
        overall_status, AlertSettings, ErrorKind, NotificationSettings, PrView, RepoId, RepoView,
        Settings, Snapshot,
    };

    #[test]
    fn machine_row_counts_connections_and_disappears_after_last_removal() {
        let mut row = MachineRow::default();
        assert_eq!(
            row.change("a".into(), Some(true)).as_deref(),
            Some("机器：1 台在线，0 台离线")
        );
        row.change("b".into(), Some(true));
        let text = row.change("c".into(), Some(false));
        assert_eq!(text.as_deref(), Some("机器：2 台在线，1 台离线"));
        assert_eq!(row.change("c".into(), Some(false)), text);
        row.alerts = 2;
        assert_eq!(
            row.text().as_deref(),
            Some("机器：2 台在线，1 台离线，2 项告警")
        );
        row.alerts = 0;
        assert_eq!(
            row.change("b".into(), Some(false)).as_deref(),
            Some("机器：1 台在线，2 台离线")
        );
        row.change("a".into(), None);
        row.change("c".into(), None);
        assert_eq!(row.change("b".into(), None), None);
    }

    fn state(auth: AuthView, statuses: &[Status]) -> AppState {
        let prs = statuses
            .iter()
            .map(|status| PrView {
                number: 1,
                title: String::new(),
                author: String::new(),
                draft: false,
                html_url: None,
                head_ref: None,
                head_sha: String::new(),
                created_at: None,
                updated_at: None,
                status: *status,
                loaded: true,
                error: None,
                runs: Vec::new(),
            })
            .collect();
        AppState {
            revision: 1,
            starting: false,
            monitor: Snapshot {
                auto_add_error: None,
                revision: 1,
                auth,
                only_mine: false,
                overall: overall_status(statuses),
                rate_limited_until: None,
                repos: vec![RepoView {
                    repo: RepoId::new("octo", "hello"),
                    loaded: true,
                    error: None,
                    actions: vec![],
                    actions_loaded: true,
                    actions_error: None,
                    prs,
                }],
            },
            settings: Settings {
                auto_add: true,
                only_mine: false,
                notifications: NotificationSettings::default(),
                alerts: AlertSettings::default(),
            },
            config_problem: None,
            settings_unsaved: false,
            token_problem: None,
        }
    }

    fn valid(statuses: &[Status]) -> AppState {
        state(
            AuthView::Valid {
                login: "alice".into(),
            },
            statuses,
        )
    }

    #[test]
    fn icon_follows_the_overall_status() {
        for (status, icon) in [
            (Status::Failed, Icon::Failed),
            (Status::NeedsAttention, Icon::Attention),
            (Status::Running, Icon::Running),
            (Status::Queued, Icon::Running),
            (Status::Passed, Icon::Passed),
            (Status::NoChecks, Icon::Idle),
            (Status::Cancelled, Icon::Idle),
            (Status::Unknown, Icon::Idle),
        ] {
            assert_eq!(View::new(&valid(&[status])).icon, icon, "{status:?}");
        }
    }

    #[test]
    fn actions_leave_icon_and_counts_unchanged() {
        let mut state = valid(&[Status::Passed]);
        let before = View::new(&state);
        let repo = &mut state.monitor.repos[0];
        repo.actions_error = Some(ErrorKind::Network);
        repo.actions.push(pr_monitor_core::RunView {
            id: 1,
            name: None,
            run_number: None,
            display_title: None,
            actor: None,
            head_branch: None,
            status: Status::Failed,
            event: None,
            attempt: None,
            html_url: None,
            started_at: None,
            completed_at: None,
            jobs: None,
            jobs_error: None,
        });
        assert_eq!(View::new(&state), before);
    }

    #[test]
    fn summary_counts_pull_requests() {
        use Status::*;
        assert_eq!(View::new(&valid(&[])).summary, "进行中 0，失败 0");
        let mut state = valid(&[Failed, Running, Queued, Passed, NeedsAttention, Failed]);
        assert_eq!(View::new(&state).summary, "进行中 2，失败 2，需要处理 1");
        state.monitor.repos[0].prs[0].loaded = false;
        state.monitor.repos[0].error = Some(ErrorKind::Network);
        assert_eq!(
            View::new(&state).summary,
            "进行中 2，失败 1，需要处理 1（数据可能已过期）"
        );
    }

    #[test]
    fn token_trouble_comes_first() {
        let view = |auth| View::new(&state(auth, &[Status::Passed]));
        let missing = view(AuthView::Missing);
        assert_eq!(missing.icon, Icon::Attention);
        assert_eq!(missing.summary, "需要设置 GitHub Token");
        assert_eq!(view(AuthView::Invalid).icon, Icon::Attention);
        assert_eq!(
            view(AuthView::Verifying { error: None }).summary,
            "正在验证 GitHub Token"
        );
        assert_eq!(
            view(AuthView::Verifying {
                error: Some(ErrorKind::Network)
            })
            .summary,
            "暂时无法连接 GitHub"
        );
        let mut starting = state(AuthView::Missing, &[]);
        starting.starting = true;
        assert_eq!(View::new(&starting).icon, Icon::Idle, "no false alarm");
    }

    #[test]
    fn every_icon_loads() {
        for icon in [
            Icon::Idle,
            Icon::Passed,
            Icon::Running,
            Icon::Attention,
            Icon::Failed,
        ] {
            let image = icon.image().unwrap();
            assert_eq!((image.width(), image.height()), (44, 44));
            assert!(image
                .rgba()
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] == 0));
            assert!(image
                .rgba()
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] == 255));
        }
    }
}
