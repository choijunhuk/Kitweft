use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::worktrees::{self as core, Tree};
use std::path::PathBuf;

pub struct OpenTree(pub PathBuf);
pub struct PrepareOrder(pub String, pub String);
impl EventEmitter<PrepareOrder> for Worktrees {}

struct Compared {
    result: core::overlap::Comparison,
    index: Vec<(usize, usize)>,
    order: Option<(String, String)>,
}

pub struct AssignEdit(pub PathBuf);
impl EventEmitter<AssignEdit> for Worktrees {}

pub struct Worktrees {
    root: PathBuf,
    field: Entity<TextInput>,
    executable: Entity<TextInput>,
    compose_file: Entity<TextInput>,
    plan: Option<core::ServicePlan>,
    service: Option<core::Service>,
    last_exit: Option<String>,
    rows: Vec<Tree>,
    from: Option<usize>,
    role_pair: Option<[core::EditTarget; 2]>,
    compared: Option<Compared>,
    remove: Option<PathBuf>,
    pending_review: Option<Tree>,
    message: String,
    busy: bool,
}

impl EventEmitter<OpenTree> for Worktrees {}

impl Worktrees {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            field: cx.new(|cx| TextInput::new(cx, "Worktree name")),
            executable: cx.new(|cx| TextInput::new(cx, "Executable")),
            compose_file: cx.new(|cx| TextInput::new(cx, "Compose file")),
            plan: None,
            service: None,
            last_exit: None,
            rows: Vec::new(),
            from: None,
            role_pair: None,
            compared: None,
            remove: None,
            pending_review: None,
            message: "Select Refresh to inspect linked worktrees".into(),
            busy: false,
        }
    }

    pub fn has_service(&self) -> bool {
        self.service.is_some()
    }
    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(service) = &mut self.service
            && let Ok(Some(status)) = service.try_wait()
        {
            self.last_exit = Some(format!("Service exited · {:?}", status.code()));
            self.service = None;
        }
        self.run(None, cx);
    }

    pub fn compare_roles(&mut self, pair: [core::EditTarget; 2], cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.role_pair = Some(pair);
        self.run(None, cx);
    }
    fn run(&mut self, action: Option<Action>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.from = None;
        self.compared = None;
        self.pending_review = None;
        self.remove = None;
        self.message = "Reading Git worktrees…".into();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move {
            let result = match action {
                None => Ok(String::from("Worktree list refreshed")),
                Some(Action::Create(branch)) => {
                    core::create(&root, &branch).map(|p| format!("Created {}", p.display()))
                }
                Some(Action::Acknowledge(tree)) => core::acknowledge_edit(&root, &tree)
                    .map(|_| "Edit review recorded. No command restarted.".into()),
                Some(Action::Remove(path)) => {
                    core::remove(&root, &path).map(|()| format!("Removed {}", path.display()))
                }
            };
            (result, core::list(&root))
        });
        cx.spawn(async move |this, cx| {
            let (result, rows) = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.message = result.unwrap_or_else(|e| e);
                if let Some(exit) = panel.last_exit.take() {
                    panel.message.push_str(&format!(" · {exit}"));
                }
                match rows {
                    Ok(rows) => panel.rows = rows,
                    Err(error) => {
                        panel.rows.clear();
                        panel
                            .message
                            .push_str(&format!(" · Refresh failed: {error}"));
                    }
                }
                if let Some(pair) = panel.role_pair.take() {
                    let indices = pair.map(|target| {
                        panel.rows.iter().position(|tree| {
                            tree.owned
                                && tree.available
                                && tree.path == target.path()
                                && tree.branch.as_deref() == Some(target.branch())
                                && tree.head == target.head()
                        })
                    });
                    if let [Some(left), Some(right)] = indices
                        && left != right
                    {
                        panel.from = Some(left);
                        panel.compare(right, cx);
                    } else {
                        panel.message =
                            "Role assignment changed. Refresh and select the current worktrees."
                                .into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn compare(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.compared = None;
        let Some(first) = self.from else {
            self.from = Some(index);
            self.message = "Select another worktree to compare saved changes.".into();
            cx.notify();
            return;
        };
        if first == index {
            self.from = None;
            self.message = "Comparison cleared".into();
            cx.notify();
            return;
        }
        let (Some(left), Some(right)) =
            (self.rows.get(first).cloned(), self.rows.get(index).cloned())
        else {
            return;
        };
        let root = self.root.clone();
        self.busy = true;
        self.message = "Comparing saved files against the common Git ancestor…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let result = core::overlap::compare(&root, &left, &right)?;
            let index = result
                .paths
                .iter()
                .enumerate()
                .flat_map(|(i, (_, regions))| (0..regions.len()).map(move |j| (i, j)))
                .collect();
            let label = |t: &Tree| t.branch.clone().unwrap_or_else(|| t.head.clone());
            let message = format!(
                "{} ↔ {} · {} paths to review · base {} · saved files only",
                label(&left),
                label(&right),
                result.paths.len(),
                result.base
            );
            let order = if result.clean
                && left.path != root
                && right.path != root
                && !left.dirty
                && !right.dirty
                && left.pending_edit.is_none()
                && right.pending_edit.is_none()
            {
                left.branch
                    .zip(right.branch)
                    .filter(|(a, b)| !a.contains(',') && !b.contains(','))
            } else {
                None
            };
            Ok::<_, String>((
                message,
                Compared {
                    result,
                    index,
                    order,
                },
            ))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok((message, report)) => {
                        s.message = message;
                        s.compared = Some(report);
                    }
                    Err(e) => s.message = e,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn overlaps(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.compared.as_ref().map_or(0, |r| r.index.len());
        uniform_list(
            "worktree-overlaps",
            count,
            cx.processor(|s, range: std::ops::Range<usize>, _, _| {
                use core::overlap::Region;
                range
                    .filter_map(|row| {
                        let report = s.compared.as_ref()?;
                        let &(i, j) = report.index.get(row)?;
                        let (path, regions) = report.result.paths.get(i)?;
                        let (label, color) = match regions.get(j)? {
                            Region::Lines(a, b) => (format!("Lines {a}–{b}"), 0xffad97),
                            Region::InsertionAfter(0) => ("Insert at start".into(), 0xffad97),
                            Region::InsertionAfter(n) => (format!("Insert after {n}"), 0xffad97),
                            Region::AdjacentAfter(n) => (format!("Adjacent after {n}"), 0xecc37d),
                            Region::PathConflict => ("Path conflict?".into(), 0xffad97),
                            Region::Separate => ("Separate edits".into(), MUTED),
                            Region::Manual => ("Inspect file".into(), 0xecc37d),
                        };
                        Some(
                            div()
                                .h(px(26.))
                                .flex()
                                .gap_2()
                                .child(div().w(px(172.)).text_color(rgb(color)).child(label))
                                .child(
                                    div().flex_1().min_w_0().truncate().child(
                                        path.display().to_string().escape_debug().to_string(),
                                    ),
                                ),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .h(px(156.))
        .flex_none()
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let input = self.field.read(cx);
        if input.is_composing() {
            return;
        }
        let name = input.value().trim().to_owned();
        self.run(Some(Action::Create(name)), cx);
    }

    fn confirm_remove(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.remove.clone() else {
            return;
        };
        if self
            .service
            .as_ref()
            .is_some_and(|service| service.tree == path)
        {
            self.message = "Stop the service before removing its worktree".into();
            self.remove = None;
            cx.notify();
            return;
        }
        if !self.rows.iter().any(|r| {
            r.path == path
                && r.available
                && r.owned
                && !r.dirty
                && !r.ignored
                && !r.locked
                && r.merged
        }) {
            self.remove = None;
            self.message = "Worktree changed. Refresh before removal".into();
            cx.notify();
            return;
        }
        self.run(Some(Action::Remove(path)), cx);
    }
    fn prepare_service(&mut self, path: PathBuf, mode: Mode, cx: &mut Context<Self>) {
        if self.busy
            || self.service.is_some()
            || self.executable.read(cx).is_composing()
            || self.compose_file.read(cx).is_composing()
        {
            return;
        }
        let executable = PathBuf::from(self.executable.read(cx).value().trim());
        let profile = match mode {
            Mode::Process => core::IsolationProfile::Process,
            Mode::Sqlite => core::IsolationProfile::Sqlite,
            Mode::Compose => {
                let raw = PathBuf::from(self.compose_file.read(cx).value().trim());
                if raw.as_os_str().is_empty() {
                    self.message = "Choose a Compose file inside this worktree".into();
                    cx.notify();
                    return;
                }
                core::IsolationProfile::Compose {
                    file: if raw.is_absolute() {
                        raw
                    } else {
                        path.join(raw)
                    },
                }
            }
        };
        let settings = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .map(|home| home.join(".kitweft"));
        self.plan = None;
        let Some(settings) = settings else {
            self.message = "User settings unavailable".into();
            cx.notify();
            return;
        };
        self.busy = true;
        self.message = "Preparing worktree service…".into();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move {
            core::prepare_service_with_profile(&root, &path, &executable, &settings, profile)
        });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.message = match outcome {
                    Ok(plan) => {
                        let mode = if let Some(compose) = &plan.compose { format!("Compose project {} · file {} · no host ports or mounts accepted", compose.project, compose.file.display()) }
                            else if let Some(path) = &plan.sqlite { format!("SQLite path {} · service must honor KITWEFT_SQLITE_PATH", path.display()) }
                            else { format!("requested port {}", plan.port) };
                        let message = format!("Review launch · {} in {} · {} · data {} · cache {} · temp {} · inherited environment cleared. This is not a sandbox.", plan.executable.display(), plan.tree.display(), mode, plan.data.display(), plan.cache.display(), plan.temp.display());
                        panel.plan = Some(plan); message
                    }
                    Err(error) => error,
                };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
    fn launch_service(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.service.is_some() {
            return;
        }
        let Some(plan) = self.plan.take() else {
            return;
        };
        if self.executable.read(cx).is_composing()
            || std::path::Path::new(self.executable.read(cx).value().trim())
                .canonicalize()
                .ok()
                .as_ref()
                != Some(&plan.executable)
        {
            self.message = "Service path changed. Preview again.".into();
            cx.notify();
            return;
        }
        if let Some(compose) = &plan.compose {
            let raw = PathBuf::from(self.compose_file.read(cx).value().trim());
            let selected = if raw.is_absolute() {
                raw
            } else {
                plan.tree.join(raw)
            };
            if self.compose_file.read(cx).is_composing()
                || selected.canonicalize().ok().as_ref() != Some(&compose.file)
            {
                self.message = "Compose file selection changed. Preview again.".into();
                cx.notify();
                return;
            }
        }
        self.busy = true;
        self.message = "Rechecking worktree and starting service…".into();
        let job = cx.background_executor().spawn(async move { plan.launch() });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.message = match result {
                    Ok(service) => {
                        let summary = service.compose_project().map_or_else(
                            || format!("Started with port {} requested. Check readiness separately.", service.port),
                            |project| format!("Compose project {project} started · no host port declared. Check readiness separately."),
                        );
                        s.service = Some(service);
                        summary
                    }
                    Err(e) => e,
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn stop_service(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(service) = self.service.take() else {
            return;
        };
        self.busy = true;
        self.message = "Stopping owned service…".into();
        let job = cx.background_executor().spawn(async move {
            let mut service = service;
            let result = service.stop();
            (result, service)
        });
        cx.spawn(async move |this, cx| {
            let (result, service) = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.message = match result {
                    Ok(()) => "Service stopped".into(),
                    Err(error) => {
                        panel.service = Some(service);
                        format!("Stop failed · {error}")
                    }
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

enum Action {
    Create(String),
    Remove(PathBuf),
    Acknowledge(Tree),
}
#[derive(Clone, Copy)]
enum Mode {
    Process,
    Sqlite,
    Compose,
}

impl Render for Worktrees {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .id("worktrees-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, tree) in self.rows.iter().enumerate() {
            let path = tree.path.clone();
            let remove = path.clone();
            let name = tree.branch.as_deref().unwrap_or("Detached HEAD").to_owned();
            let state = format!(
                "{}{}{}{}{}",
                if tree.owned {
                    "Managed · "
                } else {
                    "External · "
                },
                if tree.bare {
                    "Bare repository"
                } else if !tree.available {
                    "Unavailable"
                } else if tree.dirty {
                    "Modified"
                } else {
                    "Clean"
                },
                if tree.ignored {
                    " · ignored files"
                } else {
                    ""
                },
                if tree.locked { " · locked" } else { "" },
                if tree.merged {
                    " · merged"
                } else {
                    " · unmerged"
                }
            );
            let mut row = div()
                .id(("worktree", index))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .p_3()
                .border_b_1()
                .border_color(rgb(EDGE))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(175.))
                        .child(div().text_color(rgb(MINT)).child(name))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(state))
                        .child(div().text_xs().truncate().child(path.display().to_string())),
                );
            if !tree.overlapping_paths.is_empty() {
                row = row.child(div().text_color(rgb(0xffad97)).child(format!(
                    "{} overlapping paths",
                    tree.overlapping_paths.len()
                )));
            }
            if tree.available {
                let label = match self.from {
                    None => "Compare from here",
                    Some(i) if i == index => "Clear comparison",
                    _ => "Compare edits",
                };
                row = row.child(
                    button(label)
                        .id(("overlap", index))
                        .on_click(cx.listener(move |s, _, _, cx| s.compare(index, cx))),
                );
                row = row.child(
                    button("Open")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTree(path.clone())))),
                );
            }
            if tree.available
                && tree.pending_edit.is_none()
                && tree.owned
                && !tree.dirty
                && !tree.ignored
                && !tree.locked
                && self.service.is_none()
                && tree.path != self.root
            {
                let target = tree.path.clone();
                row = row.child(
                    button("Assign to Codex role")
                        .id(("assign-edit", index))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !s.busy {
                                cx.emit(AssignEdit(target.clone()));
                            }
                        })),
                );
            }
            if tree.pending_edit.is_some() {
                let pending = tree.clone();
                row = row.child(
                    button("Review pending edit")
                        .id(("pending-edit", index))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if !s.busy {
                                s.pending_review = Some(pending.clone());
                                s.remove = None;
                                cx.notify();
                            }
                        })),
                );
            }
            if tree.available && tree.pending_edit.is_none() && tree.owned && self.service.is_none()
            {
                let service_path = tree.path.clone();
                let sqlite_path = service_path.clone();
                let compose_path = service_path.clone();
                row = row
                    .child(
                        button("Prepare process")
                            .id(("prepare-process", index))
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                panel.prepare_service(service_path.clone(), Mode::Process, cx)
                            })),
                    )
                    .child(
                        button("Prepare SQLite")
                            .id(("prepare-sqlite", index))
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                panel.prepare_service(sqlite_path.clone(), Mode::Sqlite, cx)
                            })),
                    )
                    .child(
                        button("Prepare Compose")
                            .id(("prepare-compose", index))
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                panel.prepare_service(compose_path.clone(), Mode::Compose, cx)
                            })),
                    );
            }
            if tree.available
                && tree.pending_edit.is_none()
                && tree.owned
                && !tree.dirty
                && !tree.ignored
                && !tree.locked
                && tree.merged
                && !self.busy
                && !self
                    .service
                    .as_ref()
                    .is_some_and(|service| service.tree == tree.path)
            {
                row = row.child(
                    button("Remove").on_click(cx.listener(move |panel, _, _, cx| {
                        panel.pending_review = None;
                        panel.remove = Some(remove.clone());
                        cx.notify();
                    })),
                );
            }
            content = content.child(row);
        }
        div().id("worktrees").size_full().p_4().flex().flex_col().gap_3().text_sm()
            .child(div().flex().items_center().gap_3()
                .child(div().text_lg().child(super::locale::tr("Worktrees")))
                .child(button("Refresh").on_click(cx.listener(|panel, _, _, cx| panel.refresh(cx)))))
            .child(div().text_color(rgb(MUTED)).child(self.message.clone()))
            .child(div().flex().items_center().gap_2()
                .child(div().flex_1().min_w_0().h(px(30.)).bg(rgb(0x17232b)).child(self.field.clone()))
                .child(button("Create branch worktree").on_click(cx.listener(|panel, _, _, cx| panel.create(cx)))))
            .child(div().text_xs().text_color(rgb(MUTED))
                .child(super::locale::tr("Create checks out a new branch and may run Git hooks. Managed worktrees appear next to the main repository.")))
            .child(div().flex().gap_2().child(super::locale::tr("Service executable, docker or docker-compose")).child(div().w(px(330.)).h(px(30.)).bg(rgb(0x17232b)).child(self.executable.clone()))
                .when(self.plan.is_some(), |row| row.child(button("Confirm launch").on_click(cx.listener(|panel, _, _, cx| panel.launch_service(cx)))))
                .when(self.service.is_some(), |row| row.child(button("Stop service").on_click(cx.listener(|panel, _, _, cx| panel.stop_service(cx)))))
            )
            .child(div().flex().gap_2().child(super::locale::tr("Compose file under selected worktree")).child(div().w(px(330.)).h(px(30.)).bg(rgb(0x17232b)).child(self.compose_file.clone())))
            .when_some(self.pending_review.as_ref(),|page,tree|page.child(div().border_1().border_color(rgb(0xffad97)).p_3()
                .child(format!("{} · {} · Confirm only after checking that the previous Codex task stopped and inspecting local changes.",tree.path.display(),tree.head))
                .child(button("Confirm task stopped").on_click(cx.listener(|s,_,_,cx|{
                    if let Some(tree)=s.pending_review.take(){s.run(Some(Action::Acknowledge(tree)),cx);}
                })))
                .child(button("Cancel").on_click(cx.listener(|s,_,_,cx|{s.pending_review=None;cx.notify();})))))
            .when_some(self.remove.as_ref(), |page, path| page.child(div().id("remove-review")
                .p_3().border_1().border_color(rgb(0xffad97))
                .child(format!("Remove clean, merged worktree at {}?", path.display()))
                .child(div().flex().gap_2()
                    .child(button("Cancel").on_click(cx.listener(|panel, _, _, cx| { panel.remove = None; cx.notify(); })))
                    .child(button("Confirm remove").on_click(cx.listener(|panel, _, _, cx| panel.confirm_remove(cx)))))))
            .when(self.compared.as_ref().is_some_and(|r|!r.index.is_empty()),|page|page.child(self.overlaps(cx)))
            .when_some(self.compared.as_ref().and_then(|r|r.order.clone()),|page,(left,right)|{
                page.child(div().flex().gap_2()
                    .child(button("Prepare integration order").on_click(cx.listener(move |_,_,_,cx|cx.emit(PrepareOrder(left.clone(),right.clone())))))
                    .child(super::locale::tr("Committed branches only · preview again before testing")))
            })
            .child(content)
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Worktrees {
    pub(super) fn test_pair(&mut self, cx: &mut Context<Self>) {
        for branch in ["left", "right"] {
            let i = self
                .rows
                .iter()
                .position(|t| t.branch.as_deref() == Some(branch))
                .unwrap();
            self.compare(i, cx);
        }
    }
    pub(super) fn test_order_handoff(&self, cx: &mut Context<Self>) {
        let report = self.compared.as_ref().expect(&self.message);
        assert_eq!(
            report.result.paths[0].1,
            [core::overlap::Region::Lines(1, 1)]
        );
        let (a, b) = report.order.clone().unwrap();
        cx.emit(PrepareOrder(a, b));
    }
}
