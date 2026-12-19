use super::*;
use serde_json::Value;

pub(super) struct GitOverview {
    branch: String,
    changed: usize,
    staged: usize,
    unstaged: usize,
    pub(super) files: Vec<git::Change>,
}

impl GitOverview {
    pub(super) fn new(branch: String, changes: &[git::Change]) -> Self {
        Self {
            branch,
            changed: changes.len(),
            staged: changes.iter().filter(|c| c.staged).count(),
            unstaged: changes.iter().filter(|c| c.unstaged).count(),
            files: changes.iter().take(12).cloned().collect(),
        }
    }
    pub(super) fn label(&self) -> String {
        format!(
            "{} · {} {} · {} {} · {} {}",
            self.branch,
            locale::tr("Changed files"),
            self.changed,
            locale::tr("Staged"),
            self.staged,
            locale::tr("Unstaged"),
            self.unstaged
        )
    }
}

impl Workspace {
    pub(super) fn git_setup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(0x17222e))
            .child(locale::tr(
                "Git was not found. You can still edit and save files.",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(button("Git installation guide").on_click(
                        cx.listener(|_, _, _, cx| cx.open_url("https://git-scm.com/downloads")),
                    ))
                    .child(
                        button("Check Git again")
                            .on_click(cx.listener(|s, _, _, cx| s.browse(s.root.clone(), cx))),
                    ),
            )
    }

    pub(super) fn project_overview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use locale::tr;
        let title = |key| {
            div()
                .mt_3()
                .text_color(rgb(MINT))
                .font_weight(FontWeight::BOLD)
                .child(tr(key))
        };
        let mut page = div()
            .id("project-overview")
            .size_full()
            .overflow_y_scroll()
            .p_5()
            .flex()
            .flex_col()
            .gap_2()
            .text_sm()
            .child(div().text_lg().child(label(&self.root)))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child(self.root.display().to_string()),
            )
            .child(self.stack_label.clone())
            .child(title("Local Git snapshot"));
        if self.git_available {
            page = page.child(
                div()
                    .flex()
                    .gap_2()
                    .flex_wrap()
                    .when(!self.git_busy, |row| {
                        row.child(
                            button("Trust & inspect Git")
                                .on_click(cx.listener(|s, _, _, cx| s.inspect(cx))),
                        )
                    })
                    .child(
                        button("Branches & commit")
                            .on_click(cx.listener(|s, _, _, cx| s.show_tool(Pane::Source, cx))),
                    )
                    .child(
                        button("Git remotes")
                            .on_click(cx.listener(|s, _, _, cx| s.show_tool(Pane::Remote, cx))),
                    ),
            );
            if let Some(summary) = &self.git_summary {
                page = page
                    .child(summary.label())
                    .child(div().text_color(rgb(MUTED)).child(tr(
                        "Tracking uses the last fetched refs. Refresh after changes.",
                    )));
                for file in &summary.files {
                    let state = match (file.staged, file.unstaged) {
                        (true, true) => "Mixed",
                        (true, false) => "Staged",
                        _ => "Unstaged",
                    };
                    page =
                        page.child(
                            div()
                                .flex()
                                .gap_2()
                                .child(div().text_color(rgb(MUTED)).child(tr(state)))
                                .child(div().flex_1().truncate().child(
                                    file.path.to_string_lossy().replace(char::is_control, "�"),
                                )),
                        );
                }
                if summary.changed > summary.files.len() {
                    page = page.child(tr("Showing the first 12 files"));
                }
            } else {
                page = page.child(tr("Git status not checked"));
            }
            page = page.child(title("Open pull requests"));
            match self.remotes.read(cx).recent_pull_requests() {
                None => page = page.child(tr("Refresh GitHub in Remotes to see pull requests")),
                Some([]) => page = page.child(tr("No open pull requests in the last check")),
                Some(items) => {
                    for item in items.iter().take(5) {
                        page = page.child(div().truncate().child(item.clone()));
                    }
                    if items.len() > 5 {
                        page = page.child(tr("Showing the first 5 pull requests"));
                    }
                }
            }
        } else if self.git_missing {
            page = page.child(self.git_setup(cx));
        } else {
            page = page.child(tr("No Git repository detected"));
        }
        page = page.child(title("Services and ports"));
        let mut services = 0;
        for (index, tab) in self.shells.iter().enumerate() {
            let shell = tab.read(cx);
            if shell.command.is_none() || !shell.running() || shell.remote.is_some() {
                continue;
            }
            let id = tab.entity_id();
            services += 1;
            page = page.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(format!("PID {} · {}", shell.pid, shell.summary()))
                    .child(
                        button("Show session")
                            .id(("project-service", index))
                            .on_click(cx.listener(move |s, _, _, cx| s.resume_shell(id, cx))),
                    ),
            );
        }
        if services == 0 {
            page = page.child(tr("No live services in this window"));
        }
        page = page
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("Processes")
                            .on_click(cx.listener(|s, _, _, cx| s.show_tool(Pane::Monitor, cx))),
                    )
                    .child(
                        button("Workspace return")
                            .on_click(cx.listener(|s, _, _, cx| s.show_tool(Pane::Recovery, cx))),
                    ),
            )
            .child(title("AI activity and next actions"));
        if self.mission.read(cx).activity().is_none()
            && self.providers.read(cx).running_provider().is_none()
            && !self
                .agent
                .as_ref()
                .is_some_and(|agent| agent.read(cx).running() || agent.read(cx).awaiting_approval())
        {
            page = page.child(tr("No active AI tasks in this window"));
        }
        page.child(self.attention(cx))
    }
}

fn recent(meta: &Value, current: &Path) -> (Vec<PathBuf>, usize) {
    let mut rows: Vec<_> = meta
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, entry)| {
            let path = Path::new(name);
            if !path.is_absolute() || path == current || entry["archived"] == true {
                return None;
            }
            let favorite = entry["favorite"] == true;
            let opened = entry["opened"].as_u64();
            (favorite || opened.is_some()).then_some((!favorite, std::cmp::Reverse(opened), path))
        })
        .collect();
    rows.sort_unstable();
    let mut paths = Vec::new();
    let mut favorites = 0;
    for (ordinary, _, path) in rows {
        if ordinary && paths.len() - favorites == 5 {
            break;
        }
        if (!ordinary && favorites == 5) || !path.is_dir() {
            continue;
        }
        paths.push(path.to_owned());
        if !ordinary {
            favorites += 1;
        }
    }
    (paths, favorites)
}

fn ci_message(summary: Option<(usize, usize)>) -> String {
    match summary {
        None => "GitHub status unavailable · refresh in Remotes".into(),
        Some((failed, prs)) => {
            format!("Last GitHub check · {failed} failed runs · {prs} open pull requests")
        }
    }
}

impl Workspace {
    pub(super) fn load_recent(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let current = root.clone();
        let job = cx.background_executor().spawn(async move {
            let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
            let meta =
                kitweft_core::catalog::details(&PathBuf::from(home).join(".kitweft/projects.json"))
                    .ok()?;
            Some(recent(&meta, &current.canonicalize().ok()?))
        });
        self.recent_load = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if s.root == root {
                    let (paths, favorites) = result.unwrap_or_default();
                    s.recent = Some(paths);
                    s.favorite_count = favorites;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn resource_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use kitweft_core::resources;
        let mut row = div()
            .id("capacity")
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .child(super::locale::tr("Parallel jobs per scheduler"));
        for (limit, title) in [(1u8, "Low · 1"), (2, "2 jobs"), (3, "3 jobs")] {
            row = row.child(
                button(title)
                    .when(resources::limit(3) == limit as usize, |d| {
                        d.text_color(rgb(MINT))
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.auto_budget = None;
                        resources::set_limit(limit);
                        s.notice = "Session limit updated · running jobs continue".into();
                        cx.notify();
                    })),
            );
        }
        row.child(
            button("Auto")
                .when(self.auto_budget.is_some(), |d| d.text_color(rgb(MINT)))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.auto_budget = Some(cx.spawn(async move |this, cx| {
                        let mut first = true;
                        loop {
                            let capacity = cx
                                .background_executor()
                                .spawn(async { resources::sample() })
                                .await;
                            if this
                                .update(cx, |s, cx| {
                                    if s.auto_budget.is_none() {
                                        return false;
                                    }
                                    let next = capacity.suggested();
                                    let changed = resources::limit(3) != next as usize;
                                    resources::set_limit(next);
                                    if first {
                                        s.notice = format!(
                                            "{} CPU threads · {} · {} · Auto limit {next}",
                                            capacity.threads,
                                            capacity.memory_mib.map_or_else(
                                                || "RAM unknown".into(),
                                                |v| format!("{v} MiB RAM")
                                            ),
                                            match capacity.on_battery {
                                                Some(true) => "Battery",
                                                Some(false) => "AC power",
                                                None => "Power source unknown",
                                            }
                                        );
                                    }
                                    if first || changed {
                                        cx.notify();
                                    }
                                    true
                                })
                                .ok()
                                != Some(true)
                            {
                                break;
                            }
                            first = false;
                            cx.background_executor()
                                .timer(std::time::Duration::from_secs(120))
                                .await;
                        }
                    }));
                    cx.notify();
                })),
        )
    }

    pub(super) fn open_home_ci(&mut self, remote: EntityId, id: u64, cx: &mut Context<Self>) {
        if self.remotes.entity_id() != remote {
            return;
        }
        self.show_tool(Pane::Remote, cx);
        if self.pane == Pane::Remote {
            self.remotes.update(cx, |p, cx| p.focus_failure(id, cx));
        }
    }

    pub(super) fn open_failed_service(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if let Some(index) = self
            .shells
            .iter()
            .position(|t| t.entity_id() == id && t.read(cx).failed_service())
        {
            self.active_shell = Some(index);
            self.show_agent = false;
            self.show_services = false;
            self.sync_shell_split(cx);
        } else {
            self.notice = locale::tr("Service log is no longer available").into();
        }
        cx.notify();
    }

    pub(super) fn open_home_step(
        &mut self,
        owner: EntityId,
        target: &workflow::HomeStep,
        cx: &mut Context<Self>,
    ) {
        if self.workflow.entity_id() != owner {
            return;
        }
        self.show_tool(Pane::Workflow, cx);
        if self.pane == Pane::Workflow {
            self.workflow
                .update(cx, |p, cx| p.focus_home_step(target, cx));
        }
    }

    pub(super) fn attention(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_2().text_sm();
        let row = |message: String, target: Pane, action: &'static str| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().flex_1().truncate().child(message))
                .child(
                    button(action)
                        .on_click(cx.listener(move |s, _, _, cx| s.show_tool(target, cx))),
                )
        };
        let ci = self.remotes.read(cx).ci_summary();
        let workflow = self.workflow.read(cx).attention();
        if let Some(agent) = self.agent.as_ref().map(|a| a.read(cx))
            && (agent.awaiting_approval() || agent.running())
        {
            list = list.child(
                button(if agent.awaiting_approval() {
                    "Review pending Codex approval"
                } else {
                    "View active Codex turn"
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    if s.agent
                        .as_ref()
                        .is_some_and(|a| a.read(cx).awaiting_approval() || a.read(cx).running())
                    {
                        s.show_agent = true;
                        s.active_shell = None;
                        s.show_services = false;
                        s.sync_shell_split(cx);
                        cx.notify();
                    }
                })),
            );
        }
        for (index, role, instance) in self.mission.read(cx).pending_roles() {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(rgb(0xffbc87))
                            .child(format!("#{} · {role}", index + 1)),
                    )
                    .child(
                        button("Review role approval")
                            .id(("role-approval", index))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.show_tool(Pane::Control, cx);
                                if s.pane == Pane::Control {
                                    s.mission.update(cx, |panel, cx| {
                                        panel.review_pending(index, instance, cx)
                                    });
                                }
                            })),
                    ),
            );
        }
        let owner = self.workflow.entity_id();
        let targets = self.workflow.read(cx).home_steps();
        let visible_outcomes = targets.iter().filter(|t| t.unresolved()).count();
        for (index, target) in targets.into_iter().enumerate() {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().truncate().child(target.label()))
                    .child(button("Review step").id(("home-step", index)).on_click(
                        cx.listener(move |s, _, _, cx| s.open_home_step(owner, &target, cx)),
                    )),
            );
        }
        let saved = workflow.unresolved.saturating_sub(visible_outcomes);
        if saved > 0 {
            list = list.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(format!("{saved} external outcomes need verification"))
                    .child(
                        button("Review outcomes").on_click(cx.listener(move |s, _, _, cx| {
                            if s.workflow.entity_id() != owner {
                                return;
                            }
                            s.show_tool(Pane::Workflow, cx);
                            if s.pane == Pane::Workflow {
                                s.workflow.update(cx, |p, cx| p.show_records(cx));
                            }
                        })),
                    ),
            );
        }
        if ci.is_some() || self.home_advanced || self.pane == Pane::Overview {
            list = list.child(row(ci_message(ci), Pane::Remote, "Remotes"));
        }
        let remote = self.remotes.entity_id();
        for (id, label) in self.remotes.read(cx).failed_checks() {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .child(format!("CI #{id} · {label}")),
                    )
                    .child(
                        button("Review CI failure")
                            .id(("home-ci", id as usize))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.open_home_ci(remote, id, cx);
                            })),
                    ),
            );
        }
        let control = self.mission.read(cx);
        if let Some(summary) = control.home_summary() {
            list = list.child(row(summary, Pane::Control, "Review mission"));
            let owner = self.mission.entity_id();
            let generation = control.generation;
            for (index, label) in control.interruptions() {
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().text_color(rgb(0xffbc87)).child(label))
                        .child(
                            button("Review interrupted task")
                                .id(("home-interrupted", index))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if s.mission.entity_id() != owner
                                        || s.mission.read(cx).generation != generation
                                    {
                                        return;
                                    }
                                    s.show_tool(Pane::Control, cx);
                                    if s.pane == Pane::Control {
                                        s.mission.update(cx, |control, cx| {
                                            control.select_role(index, cx)
                                        });
                                    }
                                })),
                        ),
                );
            }
        }
        if let Some((provider, state)) = self.providers.read(cx).home_activity() {
            let ready = state == "Answer ready";
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(super::provider_icon::icon(provider))
                    .child(
                        div()
                            .flex_1()
                            .child(format!("{provider} · {}", locale::tr(state))),
                    )
                    .child(
                        button(if ready {
                            "View latest answer"
                        } else {
                            "View request"
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.show_tool(Pane::Providers, cx);
                            if ready && s.pane == Pane::Providers {
                                s.providers.read(cx).reveal_latest();
                            }
                        })),
                    ),
            );
        }
        for (position, tab) in self
            .shells
            .iter()
            .filter(|tab| tab.read(cx).failed_service())
            .enumerate()
        {
            let id = tab.entity_id();
            let shell = tab.read(cx);
            list = list.child(
                div()
                    .id(("failed-service", position))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(rgb(0xffbc87))
                            .child(format!("PID {} · {}", shell.pid, shell.summary())),
                    )
                    .child(button("Logs").on_click(cx.listener(move |s, _, _, cx| {
                        s.open_failed_service(id, cx);
                    }))),
            );
        }
        let active = self
            .shells
            .iter()
            .filter(|tab| tab.read(cx).command.is_some() && tab.read(cx).running())
            .map(|tab| tab.read(cx).summary())
            .take(5)
            .collect::<Vec<_>>();
        if self.pane != Pane::Overview && !active.is_empty() {
            list = list.child(row(active.join(" · "), Pane::Monitor, "Check ports"));
        }
        if self.pane != Pane::Overview
            && self.git_available
            && (self.home_advanced || self.git_summary.is_some())
        {
            let git_label = self.git_summary.as_ref().map_or_else(
                || locale::tr("Git status not checked").to_owned(),
                |summary| {
                    format!(
                        "{} · {}",
                        locale::tr("Last local Git check"),
                        summary.label()
                    )
                },
            );
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(MUTED))
                            .child(git_label),
                    )
                    .when(!self.git_busy, |d| {
                        d.child(
                            button("Trust & inspect Git")
                                .on_click(cx.listener(|s, _, _, cx| s.inspect(cx))),
                        )
                    }),
            );
        }
        if self.pane != Pane::Overview && (!self.simple_home() || self.explorer == Explorer::Hidden)
        {
            list = list.child(self.project_shortcuts(cx));
        }
        list
    }

    pub(super) fn open_project_window(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.notice = match path.canonicalize() {
            Ok(root) if root == path && root.is_dir() => {
                windows::launch(root, None, None, launcher::Entry::Workspace, cx)
                    .err()
                    .unwrap_or_default()
            }
            _ => locale::tr("Project folder moved or unavailable. Refresh Projects.").into(),
        };
        cx.notify();
    }

    pub(super) fn project_shortcuts(&self, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col().gap_1().text_sm();
        let paths = self.recent.as_deref().unwrap_or_default();
        for (i, path) in paths.iter().enumerate() {
            let favorite = i < self.favorite_count;
            if i == 0 || i == self.favorite_count {
                list = list.child(div().mt_2().mb_1().text_xs().text_color(rgb(MUTED)).child(
                    locale::tr(if favorite {
                        "Favorite projects"
                    } else {
                        "Recent projects"
                    }),
                ));
            }
            let duplicate = paths
                .iter()
                .any(|p| p != path && p.file_name() == path.file_name());
            let path = path.clone();
            let other = path.clone();
            let switch = div()
                .flex_1()
                .min_w_0()
                .id(("recent-project", i))
                .role(Role::Button)
                .tab_index(0)
                .focus_visible(super::keyboard_focus)
                .aria_label(path.display().to_string())
                .cursor_pointer()
                .rounded_md()
                .p_1()
                .hover(|d| d.bg(rgb(0x25313e)))
                .child(div().truncate().child(format!(
                    "{}{}",
                    if favorite { "★ " } else { "" },
                    label(&path)
                )))
                .when(duplicate, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(path.display().to_string()),
                    )
                })
                .on_click(cx.listener(move |s, _, _, cx| s.change_root(path.clone(), cx)));
            list = list.child(
                div().flex().items_center().gap_1().child(switch).child(
                    button("New window")
                        .id(("project-window", i))
                        .aria_label(format!(
                            "{} · {}",
                            locale::tr("New window"),
                            other.display()
                        ))
                        .text_xs()
                        .px_1()
                        .flex_none()
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.open_project_window(&other, cx)),
                        ),
                ),
            );
        }
        list
    }
}

#[cfg(test)]
mod tests {
    #[::core::prelude::v1::test]
    fn overview_caps_preview_but_counts_all_mixed_paths() {
        let files = (0..21)
            .map(|index| super::git::Change {
                path: format!("item-{index}").into(),
                staged: index % 2 == 0,
                unstaged: true,
            })
            .collect::<Vec<_>>();
        let summary = super::GitOverview::new("topic".into(), &files);
        assert_eq!(
            (summary.changed, summary.staged, summary.unstaged),
            (21, 11, 21)
        );
        assert_eq!(summary.files, files[..12]);
    }

    #[::core::prelude::v1::test]
    fn recent_is_ordered_and_excludes_archived_current_and_unopened() {
        use super::{ci_message, recent};
        let current = std::env::temp_dir().join(format!("kw-recent-{}", std::process::id()));
        std::fs::create_dir(&current).unwrap();
        let mut meta = serde_json::json!({});
        for (i, name) in ["a", "b", "c", "d"].iter().enumerate() {
            std::fs::create_dir(current.join(name)).unwrap();
            meta[current.join(name).to_str().unwrap()] =
                serde_json::json!({"opened":i,"archived":i==2});
        }
        meta[current.to_str().unwrap()] = serde_json::json!({"opened":7});
        meta[current.join("removed").to_str().unwrap()] = serde_json::json!({"opened":42});
        meta["relative"] = serde_json::json!({"opened":8});
        meta[current.join("e").to_str().unwrap()] = serde_json::json!({});
        assert_eq!(
            recent(&meta, &current).0,
            ["d", "b", "a"].map(|p| current.join(p))
        );
        std::fs::create_dir(current.join("e")).unwrap();
        for name in ["a", "c", "e"] {
            meta[current.join(name).to_str().unwrap()]["favorite"] = serde_json::json!(true);
        }
        let (paths, favorites) = recent(&meta, &current);
        assert_eq!(favorites, 2);
        assert_eq!(paths, ["a", "e", "d", "b"].map(|p| current.join(p)));
        std::fs::remove_dir_all(&current).unwrap();
        assert!(ci_message(None).contains("unavailable"));
        assert!(ci_message(Some((3, 2))).contains("3 failed"));
    }
}
