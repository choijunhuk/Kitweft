use super::{EDGE, MINT, MUTED, button, input::TextInput, locale};
use gpui::{prelude::*, *};
use kitweft_core::environment::managers::{self, Action, Manager};
use kitweft_core::environment::{
    self, CommandPreview, CommandReview, DependencyFinding, Inventory, PinChange, PinPreview,
};
use std::path::{Path, PathBuf};

enum PinReview {
    Create(PinPreview),
    Change(PinChange),
}
pub struct Environment {
    root: PathBuf,
    inventory: Option<Inventory>,
    version: Entity<TextInput>,
    pin: Option<PinReview>,
    manager: Manager,
    target: Entity<TextInput>,
    manager_review: Option<managers::Review>,
    commands: Vec<CommandPreview>,
    command: Option<CommandReview>,
    busy: bool,
    message: String,
    comparison: Vec<String>,
    findings: Vec<DependencyFinding>,
    advisory_file: Entity<TextInput>,
    advisory_report: Option<(String, environment::advisories::Review)>,
}

pub struct PrepareCommand(pub(super) super::LaunchReview);
impl EventEmitter<PrepareCommand> for Environment {}

fn snapshot_file(root: &Path) -> Option<PathBuf> {
    let base = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    let id = root
        .to_string_lossy()
        .bytes()
        .fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ byte as u64).wrapping_mul(0x100000001b3)
        });
    Some(PathBuf::from(base).join(format!(".kitweft/environment/{id:016x}.json")))
}

fn comparison_message(report: &[String]) -> String {
    if report.len() == 1 && report[0].starts_with("Ready for manual validation") {
        "Environment inventory matches · manual validation still needed".into()
    } else {
        format!("{} environment findings from saved snapshot", report.len())
    }
}

impl Environment {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            commands: environment::command_previews(&root),
            root,
            inventory: None,
            version: cx.new(|cx| TextInput::new(cx, "Version")),
            pin: None,
            manager: Manager::Rustup,
            target: cx.new(|cx| TextInput::command(cx, "Package name")),
            manager_review: None,
            command: None,
            busy: false,
            message: "Choose Refresh to inspect installed tools and project manifests".into(),
            comparison: Vec::new(),
            findings: Vec::new(),
            advisory_file: cx.new(|cx| TextInput::command(cx, "Advisory file")),
            advisory_report: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    fn preview_pin(&mut self, tool: &'static str, cx: &mut Context<Self>) {
        if self.busy || self.version.read(cx).is_composing() {
            return;
        }
        let version = self.version.read(cx).value().trim();
        match environment::preview_pin(&self.root, tool, version)
            .map(PinReview::Create)
            .or_else(|error| {
                if error.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
                environment::preview_pin_change(&self.root, tool, version).map(PinReview::Change)
            }) {
            Ok(preview) => {
                self.message = locale::tr("Review the project version file before applying").into();
                self.pin = Some(preview);
            }
            Err(error) => {
                self.message = error.to_string();
                self.pin = None;
            }
        }
        cx.notify();
    }

    fn create_pin(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.version.read(cx).is_composing() {
            return;
        }
        let Some(preview) = self.pin.take() else {
            return;
        };
        let version = match &preview {
            PinReview::Create(pin) => &pin.version,
            PinReview::Change(pin) => &pin.version,
        };
        if self.version.read(cx).value().trim() != version {
            self.message = "Version changed after preview. Preview it again.".into();
            cx.notify();
            return;
        }
        self.busy = true;
        let job = cx.background_executor().spawn(async move {
            match preview {
                PinReview::Create(plan) => environment::create_pin(&plan),
                PinReview::Change(plan) => environment::apply_pin_change(&plan),
            }
        });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.message = match outcome {
                    Ok(()) => {
                        panel.command = None;
                        panel.inventory = None;
                        panel.comparison.clear();
                        panel.findings.clear();
                        locale::tr("Version file saved. Refresh to check the active tool.").into()
                    }
                    Err(error) => format!("Version file not saved · {error}"),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn preview_manager(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.busy || self.target.read(cx).is_composing() {
            return;
        }
        self.manager_review = None;
        let root = self.root.clone();
        let manager = self.manager;
        let target = self.target.read(cx).value().to_owned();
        self.busy = true;
        let job = cx
            .background_executor()
            .spawn(async move { managers::review(&root, manager, action, &target) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(plan) if plan.matches(panel.manager, panel.target.read(cx).value()) => {
                        panel.message = locale::tr(plan.scope()).into();
                        panel.manager_review = Some(plan);
                    }
                    Ok(_) => panel.message = "Target changed. Preview again.".into(),
                    Err(error) => panel.message = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn prepare_manager(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.target.read(cx).is_composing() {
            return;
        }
        if let Some(plan) = self.manager_review.take() {
            if plan.matches(self.manager, self.target.read(cx).value()) {
                cx.emit(PrepareCommand(super::LaunchReview::Manager(plan)));
            } else {
                self.message = "Target changed. Preview again.".into();
            }
            cx.notify();
        }
    }
    fn choose_command(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(command) = self.commands.get(index).cloned() else {
            return;
        };
        self.busy = true;
        self.command = None;
        self.message = "Reviewing local dependency files…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { environment::review_command(&root, command) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(review) => {
                        panel.message =
                            format!("Review {} before preparing", review.command.command);
                        panel.command = Some(review);
                    }
                    Err(error) => panel.message = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn dispatch_command(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(command) = self.command.take() else {
            return;
        };
        self.busy = true;
        self.message = "Rechecking dependency files…".into();
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { environment::confirm_command(&command).map(|_| command) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(command) => {
                        panel.command = Some(command.clone());
                        panel.message = "Review the Services message. Nothing has run.".into();
                        cx.emit(PrepareCommand(super::LaunchReview::Dependency(command)));
                    }
                    Err(error) => panel.message = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_advisories(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.advisory_file.read(cx).is_composing() {
            return;
        }
        let original = self.advisory_file.read(cx).value().to_owned();
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(super::locale::tr("Choose OSV file").into()),
        });
        cx.spawn(async move |this, cx| {
            let answer = choice.await;
            let _ = this.update(cx, |panel, cx| {
                let field = panel.advisory_file.read(cx);
                if panel.busy || field.is_composing() || field.value() != original {
                    return;
                }
                match answer {
                    Ok(Ok(Some(paths))) if paths.len() == 1 => {
                        if let Some(path) = paths[0]
                            .to_str()
                            .filter(|p| !p.chars().any(char::is_control))
                        {
                            panel
                                .advisory_file
                                .update(cx, |input, cx| input.set(path.into(), cx));
                            panel.advisory_report = None;
                            panel.message.clear();
                        } else {
                            panel.message = "Unsupported OSV file path".into();
                        }
                    }
                    Ok(Err(e)) => panel.message = e.to_string(),
                    _ => return,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn check_advisories(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.advisory_file.read(cx).is_composing() {
            return;
        }
        let file = self.advisory_file.read(cx).value().to_owned();
        self.busy = true;
        self.advisory_report = None;
        self.message = "Checking local dependency versions…".into();
        let root = self.root.clone();
        let path = PathBuf::from(&file);
        let job = cx
            .background_executor()
            .spawn(async move { environment::advisories::check(&root, &path) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if panel.advisory_file.read(cx).value() != file {
                    panel.message = "Advisory file changed. Check again.".into();
                } else {
                    match result {
                        Ok(report) => {
                            panel.advisory_report = Some((file, report));
                            panel.message = super::locale::tr(
                                "Local snapshot only. Coverage depends on the advisory file.",
                            )
                            .into();
                        }
                        Err(e) => panel.message = format!("OSV · {e}"),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.advisory_report = None;
        self.message = "Inspecting local tools…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move {
            let inventory = environment::scan(&root)?;
            let findings = environment::analyze_dependencies(&inventory)?;
            Ok::<_, std::io::Error>((inventory, findings))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok((inventory, findings)) => {
                        panel.commands = environment::command_previews(&panel.root);
                        panel.command = None;
                        panel.message = format!(
                            "{} tools · {} dependencies",
                            inventory.tools.len(),
                            inventory.packages.len()
                        );
                        panel.inventory = Some(inventory);
                        panel.findings = findings;
                        panel.comparison.clear();
                    }
                    Err(error) => {
                        panel.inventory = None;
                        panel.findings.clear();
                        panel.comparison.clear();
                        panel.pin = None;
                        panel.message = error.to_string();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(inventory) = &self.inventory else {
            self.message = "Refresh first".into();
            cx.notify();
            return;
        };
        let Some(file) = snapshot_file(&self.root) else {
            self.message = "User settings directory unavailable".into();
            cx.notify();
            return;
        };
        let snapshot = inventory.snapshot();
        self.busy = true;
        self.message = "Saving inventory…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            environment::save_with_recovery(&file, &snapshot)
                .map(|(changes, recovered)| (file, changes, recovered))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok((file, changes, recovered)) => {
                        panel.message = match recovered {
                            Some(old) => format!(
                                "Snapshot saved at {} · unreadable previous file preserved at {}",
                                file.display(),
                                old.display()
                            ),
                            None => format!("Snapshot saved at {}", file.display()),
                        };
                        panel.comparison = changes;
                    }
                    Err(error) => panel.message = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(inventory) = &self.inventory else {
            self.message = "Refresh first".into();
            cx.notify();
            return;
        };
        let Some(file) = snapshot_file(&self.root) else {
            self.message = "User settings directory unavailable".into();
            cx.notify();
            return;
        };
        match environment::load_snapshot(&file) {
            Ok(Some(snapshot)) => {
                self.comparison = match environment::reproduction(&snapshot, &inventory.snapshot())
                {
                    Ok(report) => report,
                    Err(error) => {
                        self.message = error.to_string();
                        cx.notify();
                        return;
                    }
                };
                self.message = comparison_message(&self.comparison);
            }
            Ok(None) => self.message = "No saved snapshot".into(),
            Err(error) => self.message = error.to_string(),
        }
        cx.notify();
    }
}

impl Render for Environment {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div()
            .id("environment")
            .size_full()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(0x11161c))
            .child(
                div()
                    .text_lg()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Development environment")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(self.root.display().to_string()),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("Refresh")
                            .on_click(cx.listener(|panel, _, _, cx| panel.refresh(cx))),
                    )
                    .child(
                        button("Compare")
                            .on_click(cx.listener(|panel, _, _, cx| panel.compare(cx))),
                    )
                    .child(
                        button("Save snapshot")
                            .on_click(cx.listener(|panel, _, _, cx| panel.export(cx))),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(self.message.clone()),
            );
        page = page
            .child(div().flex_none().text_sm().child(super::locale::tr(
                "Offline npm, Rust and Python advisory check · absolute OSV JSON file path",
            )))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(34.))
                            .bg(rgb(0x17232b))
                            .child(self.advisory_file.clone()),
                    )
                    .child(
                        button("Choose OSV file")
                            .on_click(cx.listener(|panel, _, _, cx| panel.pick_advisories(cx))),
                    )
                    .child(
                        button("Check local advisories")
                            .on_click(cx.listener(|panel, _, _, cx| panel.check_advisories(cx))),
                    ),
            );
        if let Some((file, report)) = &self.advisory_report
            && self.advisory_file.read(cx).value() == file
        {
            let mut rows = div()
                .id("local-advisories")
                .flex_none()
                .max_h(px(180.))
                .overflow_y_scroll()
                .child(div().child(format!(
                    "{} versions · {} advisories · {} skipped · {} findings",
                    report.packages,
                    report.advisories,
                    report.skipped,
                    report.findings.len()
                )))
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr(
                    "Local snapshot only. Coverage depends on the advisory file.",
                )));
            if !report.uncovered.is_empty() {
                rows = rows.child(div().text_color(rgb(0xffc785)).child(format!(
                    "No advisory coverage · {}",
                    report.uncovered.join(", ")
                )));
            }
            for finding in &report.findings {
                let label = if finding.kind == "affected" {
                    "Affected version"
                } else {
                    "Review version range"
                };
                rows = rows.child(div().text_color(rgb(0xffc785)).child(format!(
                    "{} · {} · {}",
                    super::locale::tr(label),
                    finding.name,
                    finding.detail
                )));
            }
            page = page.child(rows);
        }
        page = page
            .child(
                div()
                    .mt_3()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Project version pin")),
            )
            .child(div().text_sm().text_color(rgb(MUTED)).child(locale::tr(
                "Changes this project only. No tool is installed.",
            )))
            .child(
                div()
                    .h(px(28.))
                    .bg(rgb(0x17232b))
                    .child(self.version.clone()),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("Preview Rust")
                            .on_click(cx.listener(|s, _, _, cx| s.preview_pin("rustc", cx))),
                    )
                    .child(
                        button("Preview Node")
                            .on_click(cx.listener(|s, _, _, cx| s.preview_pin("node", cx))),
                    )
                    .child(
                        button("Preview Python")
                            .on_click(cx.listener(|s, _, _, cx| s.preview_pin("python3", cx))),
                    ),
            );
        if let Some(pin) = &self.pin {
            let (path, before, after, action) = match pin {
                PinReview::Create(plan) => (&plan.path, None, &plan.content, "Create reviewed pin"),
                PinReview::Change(plan) => (
                    &plan.path,
                    Some(&plan.before),
                    &plan.after,
                    "Change project version",
                ),
            };
            page = page.child(
                div()
                    .id("pin-preview")
                    .border_1()
                    .border_color(rgb(EDGE))
                    .p_3()
                    .child(path.display().to_string())
                    .when_some(before, |d, text| {
                        d.child(
                            div()
                                .text_color(rgb(MUTED))
                                .child(locale::tr("Current file")),
                        )
                        .child(text.clone())
                    })
                    .child(
                        div()
                            .text_color(rgb(MINT))
                            .child(locale::tr("Proposed file")),
                    )
                    .child(after.clone())
                    .child(button(action).on_click(cx.listener(|s, _, _, cx| s.create_pin(cx)))),
            );
        }
        let mut manager_row = div().flex().flex_wrap().gap_2();
        for manager in [
            Manager::Rustup,
            Manager::Pyenv,
            Manager::Nvm,
            Manager::Mise,
            Manager::Brew,
        ] {
            manager_row = manager_row.child(
                button(manager.name())
                    .when(self.manager == manager, |d| d.text_color(rgb(MINT)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.busy && !s.target.read(cx).is_composing() && manager != s.manager {
                            s.manager = manager;
                            s.manager_review = None;
                            s.target.update(cx, |i, cx| i.set(String::new(), cx));
                            cx.notify();
                        }
                    })),
            );
        }
        page = page
            .child(
                div()
                    .mt_3()
                    .text_color(rgb(MINT))
                    .child(locale::tr("Shared tool installations")),
            )
            .child(manager_row)
            .child(div().text_color(rgb(MUTED)).child(self.manager.hint()))
            .child(
                div()
                    .h(px(28.))
                    .bg(rgb(0x17232b))
                    .child(self.target.clone()),
            );
        let mut actions = div().flex().flex_wrap().gap_2();
        for (action, label) in [
            (Action::List, "Review versions"),
            (Action::Install, "Review install"),
            (Action::Update, "Review upgrade"),
            (Action::Remove, "Review uninstall"),
        ] {
            if action == Action::Update && !matches!(self.manager, Manager::Rustup | Manager::Brew)
            {
                continue;
            }
            actions = actions.child(
                button(label)
                    .on_click(cx.listener(move |s, _, _, cx| s.preview_manager(action, cx))),
            );
        }
        page = page.child(actions);
        if let Some(plan) = &self.manager_review {
            page = page.child(
                div()
                    .p_3()
                    .border_1()
                    .border_color(rgb(EDGE))
                    .child(locale::tr(plan.scope()))
                    .child(div().child(plan.command().to_owned()))
                    .child(
                        button("Prepare manager command")
                            .on_click(cx.listener(|s, _, _, cx| s.prepare_manager(cx))),
                    ),
            );
        }
        if !self.commands.is_empty() {
            page = page.child(div().mt_3().text_color(rgb(MINT)).child(super::locale::tr("Dependency commands")))
                .child(div().text_sm().text_color(rgb(MUTED))
                    .child(super::locale::tr("These commands may download packages or run project code. Review one before adding it to Services.")));
            for (index, item) in self.commands.iter().enumerate() {
                page =
                    page.child(
                        div()
                            .id(("operation", index))
                            .flex()
                            .gap_3()
                            .items_center()
                            .py_1()
                            .child(div().w(px(80.)).child(item.ecosystem))
                            .child(button(item.label).on_click(
                                cx.listener(move |s, _, _, cx| s.choose_command(index, cx)),
                            )),
                    );
            }
            if let Some(command) = &self.command {
                page = page.child(
                    div()
                        .id("command-preview")
                        .border_1()
                        .border_color(rgb(EDGE))
                        .p_3()
                        .child(format!(
                            "{} · {}",
                            command.command.ecosystem, command.command.label
                        ))
                        .child(command.command.command)
                        .children(
                            command
                                .impacts
                                .iter()
                                .cloned()
                                .map(|impact| div().child(impact)),
                        )
                        .child(
                            button("Use in Services")
                                .on_click(cx.listener(|s, _, _, cx| s.dispatch_command(cx))),
                        ),
                );
            }
        }
        if let Some(inventory) = &self.inventory {
            page = page.child(
                div()
                    .mt_3()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Tools")),
            );
            for (index, tool) in inventory.tools.iter().enumerate() {
                page = page.child(
                    div()
                        .id(("tool", index))
                        .flex()
                        .gap_3()
                        .border_b_1()
                        .border_color(rgb(EDGE))
                        .py_2()
                        .child(div().w(px(120.)).child(tool.name))
                        .child(
                            div()
                                .w(px(160.))
                                .child(tool.installed.clone().unwrap_or_else(|| "Missing".into())),
                        )
                        .child(div().flex_1().text_color(rgb(MUTED)).child(
                            tool.requested.as_ref().map_or_else(
                                || tool.status.to_string(),
                                |want| format!("requested {want} · {}", tool.status),
                            ),
                        )),
                );
            }
            page = page.child(
                div()
                    .mt_3()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Dependencies")),
            );
            for (index, package) in inventory.packages.iter().enumerate() {
                page = page.child(
                    div()
                        .id(("dependency", index))
                        .flex()
                        .gap_3()
                        .py_1()
                        .child(
                            div()
                                .w(px(70.))
                                .text_color(rgb(MUTED))
                                .child(package.ecosystem),
                        )
                        .child(div().flex_1().truncate().child(package.name.clone()))
                        .child(div().text_color(rgb(MUTED)).child(format!(
                            "{} · {}",
                            package.requirement,
                            package.license.as_deref().unwrap_or("license unknown")
                        ))),
                );
            }
            for (index, note) in inventory.notes.iter().enumerate() {
                page = page.child(
                    div()
                        .id(("note", index))
                        .text_color(rgb(MUTED))
                        .child(note.clone()),
                );
            }
        }
        if !self.findings.is_empty() {
            page = page.child(div().mt_3().text_color(rgb(MINT)).child(super::locale::tr("Local dependency review")))
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Possible unused and compatibility hints are local evidence, not proof. No package was changed.")));
            for (index, finding) in self.findings.iter().enumerate() {
                page = page.child(div().id(("finding", index)).text_sm().child(format!(
                    "{} · {} · {}",
                    finding.kind, finding.name, finding.detail
                )));
            }
        }
        if !self.comparison.is_empty() {
            page = page.child(
                div()
                    .mt_3()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Changes")),
            );
            for (index, change) in self.comparison.iter().enumerate() {
                page = page.child(div().id(("change", index)).child(change.clone()));
            }
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Environment {
    pub(super) fn fixture_version(&mut self, step: usize, cx: &mut Context<Self>) {
        let file = self.root.join(".nvmrc");
        let set = |s: &mut Self, value: &str, cx: &mut Context<Self>| {
            s.version
                .update(cx, |field, cx| field.set(value.into(), cx))
        };
        match step {
            0 => {
                set(self, "20.12.2", cx);
                self.preview_pin("node", cx);
                assert!(matches!(self.pin, Some(PinReview::Create(_))));
                assert!(!file.exists());
                self.create_pin(cx);
            }
            1 => {
                assert_eq!(std::fs::read_to_string(&file).unwrap(), "20.12.2\n");
                set(self, "22.0.0", cx);
                self.preview_pin("node", cx);
                assert!(
                    matches!(self.pin, Some(PinReview::Change(_))),
                    "{}",
                    self.message
                );
                set(self, "22.0.1", cx);
                self.create_pin(cx);
                assert!(!self.busy && self.pin.is_none());
                assert_eq!(std::fs::read_to_string(&file).unwrap(), "20.12.2\n");
                self.preview_pin("node", cx);
                self.create_pin(cx);
            }
            _ => assert_eq!(std::fs::read_to_string(&file).unwrap(), "22.0.1\n"),
        }
    }
    pub(super) fn fixture_tools(&mut self, step: usize, cx: &mut Context<Self>) {
        match step {
            0 => {
                self.target
                    .update(cx, |field, cx| field.set("1.85.0".into(), cx));
                self.preview_manager(Action::Remove, cx);
            }
            1 => {
                assert!(
                    self.manager_review
                        .as_ref()
                        .unwrap()
                        .command()
                        .ends_with("toolchain uninstall 1.85.0")
                );
                self.target
                    .update(cx, |field, cx| field.set("1.86.0".into(), cx));
                self.prepare_manager(cx);
                assert!(self.manager_review.is_none());
                self.preview_manager(Action::List, cx);
            }
            2 => {
                assert!(
                    self.manager_review
                        .as_ref()
                        .unwrap()
                        .command()
                        .ends_with("toolchain list")
                );
                self.prepare_manager(cx);
            }
            3 => {
                self.commands = environment::command_previews(&self.root);
                let index = self
                    .commands
                    .iter()
                    .position(|c| c.command == "npm ci")
                    .unwrap();
                self.choose_command(index, cx);
            }
            4 => self.dispatch_command(cx),
            _ => panic!("unknown test step"),
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn ready_snapshot_has_completion_message() {
        use super::comparison_message;
        assert!(
            comparison_message(&[
                "Ready for manual validation · inventory matches the saved snapshot".into()
            ])
            .contains("matches")
        );
        assert!(
            comparison_message(&["Review · missing tool".into()])
                .contains("1 environment findings")
        );
    }
}
