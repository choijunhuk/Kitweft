use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::extensions::{self, CatalogEntry, ImportPlan, Kind, Outcome, Plan, Tool};
use std::path::PathBuf;

use kitweft_core::extensions::activity::{self, Origin};
use kitweft_core::extensions::authoring::{Brief, Proposal};
use kitweft_core::workflow::demonstration::Recording;
pub(super) struct PrepareAdapter(pub Brief);
impl EventEmitter<PrepareAdapter> for Extensions {}
pub struct PrepareRecording(pub String);
impl EventEmitter<PrepareRecording> for Extensions {}

pub struct Extensions {
    origin: Origin,
    activity: Option<Vec<String>>,
    audit: Option<Vec<extensions::audit::Finding>>,
    registration: Option<extensions::audit::Registration>,
    recording: Option<Recording>,
    capturing: bool,
    root: PathBuf,
    settings: Option<PathBuf>,
    figma_url: Entity<TextInput>,
    figma_link: Option<extensions::figma::Link>,
    tools: Vec<Tool>,
    selected: Option<usize>,
    input: Entity<TextInput>,
    name: Entity<TextInput>,
    program: Entity<TextInput>,
    arguments: Entity<TextInput>,
    manifest: Entity<TextInput>,
    docs_url: Entity<TextInput>,
    examples: Entity<TextInput>,
    intent: Entity<TextInput>,
    proposal: Option<Proposal>,
    catalog_dir: Entity<TextInput>,
    catalog_query: Entity<TextInput>,
    market_repository: Entity<TextInput>,
    catalog: Vec<CatalogEntry>,
    market: Option<extensions::market::Catalog>,
    import_plan: Option<(PathBuf, ImportPlan)>,
    import_repository: Option<String>,
    plan: Option<Plan>,
    message: String,
    busy: bool,
}

fn literal_arguments(text: &str) -> std::io::Result<Vec<String>> {
    let text = text.trim();
    if text.starts_with(['[', '{', '"']) {
        return serde_json::from_str(text).map_err(|_| {
            std::io::Error::other(super::locale::tr(
                "Use one argument per line or a JSON array of strings.",
            ))
        });
    }
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn registration_arguments_are_literal_and_never_expand_shell_syntax() {
    assert!(literal_arguments("  ").unwrap().is_empty());
    assert_eq!(
        literal_arguments("--stdio\r\n\n/my folder/file\n$HOME").unwrap(),
        ["--stdio", "/my folder/file", "$HOME"]
    );
    assert_eq!(
        literal_arguments(r#"["--stdio","  spaced  ",""]"#).unwrap(),
        ["--stdio", "  spaced  ", ""]
    );
    for invalid in ["[broken", "[1]", "{}", r#""--stdio""#] {
        assert!(literal_arguments(invalid).is_err());
    }
}

impl Extensions {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let settings = extensions::settings_file();
        let (tools, message) = match settings.as_ref() {
            Some(file) => match extensions::discover(&root, file) {
                Ok(tools) => (tools, "Select a tool to review its action".into()),
                Err(error) => (Vec::new(), error.to_string()),
            },
            None => (Vec::new(), "User settings folder unavailable".into()),
        };
        Self {
            root,
            origin: Origin::Direct,
            activity: None,
            audit: None,
            registration: None,
            recording: None,
            capturing: false,
            settings,
            figma_url: cx.new(|cx| TextInput::new(cx, "Figma file URL")),
            figma_link: None,
            tools,
            selected: None,
            input: cx.new(|cx| TextInput::new(cx, "Tool input")),
            name: cx.new(|cx| TextInput::new(cx, "Name")),
            program: cx.new(|cx| TextInput::new(cx, "Executable")),
            arguments: cx.new(|cx| TextInput::new(cx, "Arguments")),
            manifest: cx.new(|cx| TextInput::new(cx, "Manifest path")),
            catalog_dir: cx.new(|cx| TextInput::new(cx, "Catalog folder")),
            catalog_query: cx.new(|cx| TextInput::new(cx, "Search catalog")),
            market_repository: cx.new(|cx| TextInput::new(cx, "GitHub repository")),
            docs_url: cx.new(|cx| TextInput::new(cx, "Official documentation URL")),
            examples: cx.new(|cx| TextInput::new(cx, "Command examples · one per line")),
            intent: cx.new(|cx| TextInput::new(cx, "Requested action")),
            proposal: None,
            catalog: Vec::new(),
            market: None,
            import_plan: None,
            import_repository: None,
            plan: None,
            message,
            busy: false,
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    fn adapter_brief(&self, cx: &App) -> std::io::Result<Brief> {
        let fields = [
            &self.name,
            &self.program,
            &self.docs_url,
            &self.examples,
            &self.intent,
        ];
        if fields.iter().any(|f| f.read(cx).is_composing()) {
            return Err(std::io::Error::other(super::locale::tr(
                "Finish typing first",
            )));
        }
        let [name, program, url, examples, intent] = fields.map(|f| f.read(cx).value().trim());
        Brief::new(
            &self.root,
            name,
            std::path::Path::new(program),
            url,
            examples,
            intent,
        )
    }

    fn request_adapter(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.capturing {
            return;
        }
        self.proposal = None;
        match self.adapter_brief(cx) {
            Ok(brief) => cx.emit(PrepareAdapter(brief)),
            Err(e) => self.message = e.to_string(),
        }
        cx.notify();
    }

    pub(super) fn receive_proposal(&mut self, brief: &Brief, reply: &str, cx: &mut Context<Self>) {
        if self.busy || self.capturing {
            return;
        }
        self.proposal = None;
        let result = self.adapter_brief(cx).and_then(|current| {
            if &current != brief {
                return Err(std::io::Error::other(super::locale::tr(
                    "Adapter inputs changed. Prepare a new draft.",
                )));
            }
            brief.review(&self.root, reply)
        });
        match result {
            Ok(proposal) => {
                self.proposal = Some(proposal);
                self.message =
                    super::locale::tr("Review the local draft. No program has run.").into();
            }
            Err(e) => self.message = e.to_string(),
        }
        cx.notify();
    }

    fn save_proposal(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.capturing || self.manifest.read(cx).is_composing() {
            return;
        }
        if self.import_plan.is_some() {
            self.message =
                super::locale::tr("Finish or cancel the current import review first.").into();
            cx.notify();
            return;
        }
        let Some(proposal) = self.proposal.as_ref() else {
            return;
        };
        if self.adapter_brief(cx).as_ref().ok() != Some(proposal.brief()) {
            self.message = super::locale::tr("Adapter inputs changed. Prepare a new draft.").into();
            self.proposal = None;
            cx.notify();
            return;
        }
        let file = PathBuf::from(self.manifest.read(cx).value().trim());
        match proposal.save(&self.root, &file) {
            Ok(()) => {
                self.proposal = None;
                self.import_plan = None;
                self.import_repository = None;
                self.message =
                    super::locale::tr("Draft saved. Preview import to review permissions.").into();
            }
            Err(e) => self.message = e.to_string(),
        }
        cx.notify();
    }

    fn adapter_authoring(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut section=div().flex_none().flex().flex_col().gap_2()
            .child(div().text_color(rgb(MINT)).child(super::locale::tr("Draft an adapter from documentation")))
            .child(super::locale::tr("Use the name and executable above. Only the URL, examples and task go into the AI draft. Verify the source yourself."));
        for (label, field, height) in [
            ("Official documentation URL", &self.docs_url, 32.),
            ("Command examples · one per line", &self.examples, 82.),
            ("Requested action", &self.intent, 44.),
        ] {
            section = section
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr(label)))
                .child(
                    div()
                        .flex_none()
                        .h(px(height))
                        .bg(rgb(0x17232b))
                        .child(field.clone()),
                );
        }
        section.child(
            button("Prepare adapter request")
                .on_click(cx.listener(|p, _, _, cx| p.request_adapter(cx))),
        )
    }

    fn review_server(&mut self, name: String, update: bool, cx: &mut Context<Self>) {
        self.start_registration(
            move |root, settings| {
                if update {
                    extensions::audit::review_digest(root, settings, &name)
                } else {
                    extensions::audit::review_registration(root, settings, &name)
                }
            },
            cx,
        );
    }

    fn review_manual_server(&mut self, cx: &mut Context<Self>) {
        if [&self.name, &self.program, &self.arguments]
            .iter()
            .any(|field| field.read(cx).is_composing())
        {
            return;
        }
        let name = self.name.read(cx).value().to_owned();
        let program = PathBuf::from(self.program.read(cx).value());
        let args = literal_arguments(self.arguments.read(cx).value());
        self.start_registration(
            move |root, settings| {
                extensions::audit::review_manual(root, settings, &name, &program, &args?)
            },
            cx,
        );
    }

    fn start_registration(
        &mut self,
        review: impl FnOnce(
            &std::path::Path,
            &std::path::Path,
        ) -> std::io::Result<extensions::audit::Registration>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.capturing || self.reviewing() {
            self.message = "Finish the active preview or recording first.".into();
            cx.notify();
            return;
        }
        let Some(settings) = self.settings.clone() else {
            return;
        };
        let root = self.root.clone();
        self.registration = None;
        self.busy = true;
        let job = cx
            .background_executor()
            .spawn(async move { review(&root, &settings) });
        cx.spawn(async move |this,cx|{
            let result=job.await;
            let _=this.update(cx,|s,cx|{
                s.busy=false;
                match result {
                    Ok(plan)=>{s.registration=Some(plan);s.message=super::locale::tr("Review the executable and arguments before registering. Nothing will run.").into();}
                    Err(e)=>s.message=e.to_string(),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
    fn confirm_server(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (Some(settings), Some(plan)) = (self.settings.clone(), self.registration.take()) else {
            return;
        };
        let name = plan.name().to_owned();
        let root = self.root.clone();
        self.busy = true;
        let job = cx
            .background_executor()
            .spawn(async move { extensions::audit::register_reviewed(&root, &settings, plan) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(()) => {
                        s.refresh(cx);
                        if let Some(index) = s.tools.iter().position(|t| t.name == name) {
                            s.choose(index, cx);
                        }
                        s.message = super::locale::tr(
                            "Registered locally. Review MCP discovery separately.",
                        )
                        .into();
                    }
                    Err(e) => s.message = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn audit_settings(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(settings) = self.settings.clone() else {
            return;
        };
        self.registration = None;
        self.audit = None;
        self.busy = true;
        self.message = super::locale::tr("Checking local declarations…").into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { extensions::audit::inspect(&root, &settings) });
        cx.spawn(async move |this, cx| {
            let rows = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.message = super::locale::tr(if rows.is_empty() {
                    "No custom entries found."
                } else {
                    "Local snapshot only. No server was launched."
                })
                .into();
                panel.audit = Some(rows);
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.plan = None;
        self.selected = None;
        self.registration = None;
        self.audit = None;
        match self
            .settings
            .as_ref()
            .map(|file| extensions::discover(&self.root, file))
        {
            Some(Ok(tools)) => {
                self.tools = tools;
                self.message = "Tool list refreshed".into();
            }
            Some(Err(error)) => self.message = error.to_string(),
            None => self.message = "User settings folder unavailable".into(),
        }
        cx.notify();
    }

    pub(super) fn reviewing(&self) -> bool {
        self.plan.is_some() || self.registration.is_some() || self.import_plan.is_some()
    }

    pub fn saved_selection(&self) -> Option<u64> {
        self.tools.get(self.selected?)?.selection_key()
    }
    pub fn restore_selection(&mut self, key: u64, cx: &mut Context<Self>) -> Result<(), String> {
        if self.busy
            || self.capturing
            || self.reviewing()
            || self.input.read(cx).is_composing()
            || !self.input.read(cx).value().is_empty()
        {
            return Err("Finish the current review and clear tool input before restoring.".into());
        }
        let settings = self.settings.as_ref().ok_or("User settings unavailable")?;
        let tools = extensions::discover(&self.root, settings).map_err(|e| e.to_string())?;
        let index = extensions::saved_selection(&tools, key)
            .ok_or("Saved tool changed or unavailable. Select it again manually.")?;
        self.tools = tools;
        self.audit = None;
        self.choose(index, cx);
        Ok(())
    }

    pub fn review_recorded(&mut self, kind: &Kind, cx: &mut Context<Self>) -> Result<(), String> {
        if self.busy || self.capturing || self.input.read(cx).is_composing() || self.reviewing() {
            return Err("Finish the current tool review or recording first.".into());
        }
        if matches!(
            kind,
            Kind::Custom(_) | Kind::ProjectMcp(..) | Kind::ManualMcp(..)
        ) || !self.input.read(cx).value().is_empty()
        {
            return Err("Clear the tool input before reviewing a recorded action.".into());
        }
        let file = self.settings.as_ref().ok_or("User settings unavailable")?;
        let tools = extensions::discover(&self.root, file).map_err(|e| e.to_string())?;
        let index = tools
            .iter()
            .position(|tool| &tool.kind == kind && tool.executable.is_some())
            .ok_or("Recorded built-in tool unavailable")?;
        self.tools = tools;
        self.choose(index, cx);
        self.origin = Origin::Workflow;
        if matches!(kind, Kind::Blender) {
            self.message = "Enter the relative .blend file and preview before launching.".into();
        } else {
            self.prepare(cx);
        }
        cx.notify();
        Ok(())
    }
    fn review_figma(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.capturing || self.figma_url.read(cx).is_composing() {
            return;
        }
        self.figma_link = match extensions::figma::Link::review(
            &self.root,
            self.figma_url.read(cx).value().trim(),
        ) {
            Ok(link) => {
                self.message.clear();
                Some(link)
            }
            Err(error) => {
                self.message = error.to_string();
                None
            }
        };
        cx.notify();
    }
    fn open_figma(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.capturing || self.figma_url.read(cx).is_composing() {
            return;
        }
        let Some(link) = self.figma_link.take() else {
            return;
        };
        let current = self.figma_url.read(cx).value().trim().to_owned();
        self.activity = None;
        self.message = match link.request(&self.root, &current, |url| cx.open_url(url)) {
            Ok(true) => {
                super::locale::tr("Figma link handed to the system. Opening is not verified.")
                    .into()
            }
            Ok(false) => {
                super::locale::tr("Link handed off but the receipt could not be updated.").into()
            }
            Err(e) => e.to_string(),
        };
        cx.notify();
    }
    fn figma_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let field = self.figma_url.read(cx);
        let valid = self
            .figma_link
            .as_ref()
            .filter(|plan| plan.matches(field.value().trim()) && !field.is_composing());
        div().flex_none().flex().flex_col().gap_2().mt_4()
            .child(div().text_color(rgb(MINT)).child(super::locale::tr("Figma file URL")))
            .child(div().h(px(34.)).bg(rgb(0x17232b)).child(self.figma_url.clone()))
            .child(button("Preview Figma link").on_click(cx.listener(|s,_,_,cx|s.review_figma(cx))))
            .when_some(valid,|page,review|page.child(review.url().to_owned())
                .child(super::locale::tr("Only the file ID and optional node are sent to the system link handler. Figma or a browser may open."))
                .child(div().flex().flex_wrap().gap_2()
                    .child(button("Open reviewed Figma link").on_click(cx.listener(|s,_,_,cx|s.open_figma(cx))))
                    .child(button("Cancel link").on_click(cx.listener(|s,_,_,cx|{s.figma_link=None;cx.notify();})))))
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.busy || index >= self.tools.len() {
            return;
        }
        self.selected = Some(index);
        self.origin = Origin::Direct;
        self.plan = None;
        self.message = format!("Selected {}", self.tools[index].name);
        cx.notify();
    }

    fn prepare(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.input.read(cx).is_composing() {
            return;
        }
        let Some(index) = self.selected else { return };
        let Some(tool) = self.tools.get(index) else {
            return;
        };
        self.plan = match extensions::prepare(&self.root, tool, self.input.read(cx).value()) {
            Ok(plan) => {
                self.message.clear();
                Some(plan)
            }
            Err(error) => {
                self.message = error.to_string();
                None
            }
        };
        cx.notify();
    }

    fn pick_pngs(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.busy || self.capturing || self.selected != Some(index) {
            return;
        }
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(super::locale::tr("Compare two PNGs").into()),
        });
        self.plan = None;
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = choice.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(Ok(Some(paths))) => s.review_png_selection(index, paths, cx),
                    Ok(Err(e)) => s.message = e.to_string(),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn review_png_selection(&mut self, index: usize, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.busy || self.capturing || self.selected != Some(index) {
            return;
        }
        self.plan = None;
        match paths.try_into() {
            Ok(pair) => self.preview_check(index, false, Some(pair), cx),
            Err(_) => {
                self.message = super::locale::tr("Select exactly two PNGs in this project").into()
            }
        }
        cx.notify();
    }

    fn preview_discovery(&mut self, index: usize, mcp: bool, cx: &mut Context<Self>) {
        self.preview_check(index, mcp, None, cx)
    }

    fn preview_check(
        &mut self,
        index: usize,
        mcp: bool,
        images: Option<[PathBuf; 2]>,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.selected != Some(index) {
            return;
        }
        let Some(tool) = self.tools.get(index).cloned() else {
            return;
        };
        let root = self.root.clone();
        self.plan = None;
        self.busy = true;
        self.message = super::locale::tr("Checking executable…").into();
        let job = cx.background_executor().spawn(async move {
            let result = if let Some(paths) = images {
                extensions::prepare_pixels(&root, &tool, paths)
            } else if mcp {
                extensions::prepare_mcp(&root, &tool)
            } else {
                extensions::prepare_capabilities(&root, &tool)
            };
            (root, tool, result)
        });
        cx.spawn(async move |this, cx| {
            let (root, tool, result) = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                if s.root != root || s.selected != Some(index) || s.tools.get(index) != Some(&tool)
                {
                    s.message = super::locale::tr("Tool changed. Preview again.").into();
                } else {
                    match result {
                        Ok(plan) => {
                            s.message.clear();
                            s.plan = Some(plan);
                        }
                        Err(e) => s.message = e.to_string(),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn cancel_launch(&mut self, cx: &mut Context<Self>) {
        self.plan = None;
        self.origin = Origin::Direct;
        self.message = super::locale::tr("Cancelled. No program was started.").into();
        cx.notify();
    }

    fn launch(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(file) = self.settings.clone() else {
            return;
        };
        if self.input.read(cx).is_composing() {
            return;
        }
        let input = self.input.read(cx).value().to_owned();
        let Some(plan) = self.plan.take() else { return };
        self.busy = true;
        self.activity = None;
        let origin = std::mem::replace(&mut self.origin, Origin::Direct);
        let kind = plan.kind().clone();
        let capability_check = plan.is_discovery();
        self.message = format!("Launching {}…", plan.name);
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { activity::execute(plan, &file, &input, origin) });
        cx.spawn(async move |this, cx| {
            let activity::Execution { result, receipt } = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.message = match &result {
                    Ok(Outcome::Launched(pid)) => format!("Started process {pid}"),
                    Ok(Outcome::Report(report)) => report.clone(),
                    Err(error) => format!("Tool request · {error}"),
                };
                if let Some(id) = receipt {
                    panel.message.push_str(&format!(" · #{id}"));
                } else {
                    panel
                        .message
                        .push_str(" · Local activity could not be recorded");
                }
                if result.is_ok()
                    && !capability_check
                    && panel.capturing
                    && let Some(recording) = panel.recording.as_mut()
                    && let Err(reason) = recording.append(&kind)
                {
                    panel.message.push_str(&format!(" · {reason}"));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_activity(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.activity.take().is_some() {
            cx.notify();
            return;
        }
        let root = self.root.clone();
        self.busy = true;
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { activity::recent(&root) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(rows) => panel.activity = Some(rows),
                    Err(e) => panel.message = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn pick_executable(&mut self, cx: &mut Context<Self>) {
        let field = self.program.read(cx);
        if self.busy || field.is_composing() {
            return;
        }
        let before = field.value().to_owned();
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(super::locale::tr("Choose executable").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = choice.await;
            let _ = this.update(cx, |panel, cx| {
                let field = panel.program.read(cx);
                if panel.busy || field.is_composing() || field.value() != before {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) if paths.len() == 1 => {
                        let path = &paths[0];
                        if let Some(value) = path
                            .to_str()
                            .filter(|s| path.is_absolute() && !s.chars().any(char::is_control))
                        {
                            panel
                                .program
                                .update(cx, |input, cx| input.set(value.to_owned(), cx));
                            if panel.name.read(cx).value().is_empty()
                                && !panel.name.read(cx).is_composing()
                                && let Some(name) = path
                                    .file_stem()
                                    .and_then(|s| s.to_str())
                                    .filter(|s| s.len() <= 80)
                            {
                                panel
                                    .name
                                    .update(cx, |input, cx| input.set(name.to_owned(), cx));
                            }
                            panel.plan = None;
                            panel.proposal = None;
                            panel.message.clear();
                        } else {
                            panel.message = super::locale::tr("Absolute executable path").into();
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

    fn inspect_mcp(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || self.program.read(cx).is_composing()
            || self.arguments.read(cx).is_composing()
        {
            return;
        }
        let program = PathBuf::from(self.program.read(cx).value());
        let checked = literal_arguments(self.arguments.read(cx).value())
            .and_then(|args| extensions::check_mcp(&self.root, &program, &args));
        self.message = match checked {
            Ok(path) => format!(
                "{} · {}",
                super::locale::tr(
                    "Static checks passed. Nothing ran. Verify the publisher before launch."
                ),
                path.display()
            ),
            Err(e) => format!("{} · {e}", super::locale::tr("MCP check blocked")),
        };
        self.plan = None;
        cx.notify();
    }

    fn register(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || [
                self.name.read(cx),
                self.program.read(cx),
                self.arguments.read(cx),
            ]
            .iter()
            .any(|field| field.is_composing())
        {
            return;
        }
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        let args = match literal_arguments(self.arguments.read(cx).value()) {
            Ok(args) => args,
            Err(error) => {
                self.message = error.to_string();
                cx.notify();
                return;
            }
        };
        self.registration = None;
        self.audit = None;
        self.message = match extensions::register(
            settings,
            &self.root,
            self.name.read(cx).value(),
            PathBuf::from(self.program.read(cx).value()).as_path(),
            &args,
        ) {
            Ok(()) => {
                let name = self.name.read(cx).value().trim().to_owned();
                self.refresh(cx);
                if let Some(index) = self
                    .tools
                    .iter()
                    .position(|tool| tool.name == name && matches!(tool.kind, Kind::Custom(_)))
                {
                    self.choose(index, cx);
                    super::locale::tr("Registered locally. Review MCP discovery separately.").into()
                } else {
                    self.message.clone()
                }
            }
            Err(error) => error.to_string(),
        };
        self.plan = None;
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(index) = self.selected else { return };
        let Some(tool) = self.tools.get(index) else {
            return;
        };
        if !matches!(
            tool.kind,
            Kind::Custom(_) | Kind::ProjectMcp(..) | Kind::ManualMcp(..)
        ) {
            return;
        }
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        self.registration = None;
        self.audit = None;
        self.message = match extensions::unregister(settings, &tool.name) {
            Ok(()) => {
                self.tools.remove(index);
                "Extension removed".into()
            }
            Err(error) => error.to_string(),
        };
        self.plan = None;
        self.selected = None;
        cx.notify();
    }
    fn browse_catalog(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || self.catalog_dir.read(cx).is_composing()
            || self.catalog_query.read(cx).is_composing()
        {
            return;
        }
        self.import_plan = None;
        self.import_repository = None;
        self.catalog.clear();
        self.market = None;
        let Some(settings) = self.settings.as_ref() else {
            self.message = "User settings folder unavailable".into();
            cx.notify();
            return;
        };
        match extensions::catalog(
            &PathBuf::from(self.catalog_dir.read(cx).value().trim()),
            self.catalog_query.read(cx).value(),
            settings,
            &self.root,
        ) {
            Ok(rows) => {
                self.message = format!(
                    "{} readable local entries · invalid manifests skipped · review one before import",
                    rows.len()
                );
                self.catalog = rows;
            }
            Err(error) => self.message = error.to_string(),
        }
        cx.notify();
    }
    fn browse_market(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || self.market_repository.read(cx).is_composing()
            || self.catalog_query.read(cx).is_composing()
        {
            return;
        }
        let Some(settings) = self.settings.clone() else {
            return;
        };
        let repository = self.market_repository.read(cx).value().trim().to_owned();
        let query = self.catalog_query.read(cx).value().to_owned();
        let root = self.root.clone();
        self.catalog.clear();
        self.market = None;
        self.import_plan = None;
        self.import_repository = None;
        self.busy = true;
        self.message = "Checking selected GitHub catalog…".into();
        cx.notify();
        let selected_repository = repository.clone();
        let selected_query = query.clone();
        let job = cx.background_executor().spawn(async move {
            extensions::market::browse(&repository, &query, &settings, &root)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if panel.market_repository.read(cx).is_composing()
                    || panel.catalog_query.read(cx).is_composing()
                    || panel.market_repository.read(cx).value().trim() != selected_repository
                    || panel.catalog_query.read(cx).value() != selected_query
                {
                    panel.message = "Catalog selection changed. Search again.".into();
                } else {
                    match result {
                        Ok(catalog) => {
                            panel.message = format!(
                                "{} GitHub entries from {} · review before import",
                                catalog.entries.len(),
                                catalog.repository
                            );
                            panel.catalog = catalog.entries.clone();
                            panel.market = Some(catalog);
                        }
                        Err(error) => panel.message = error.to_string(),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn review_catalog(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.market.as_ref().is_some_and(|catalog| {
            self.market_repository.read(cx).value().trim() != catalog.repository
        }) {
            self.catalog.clear();
            self.market = None;
            self.message = "GitHub repository changed. Search again.".into();
            cx.notify();
            return;
        }
        let Some(row) = self.catalog.get(index) else {
            return;
        };
        self.manifest.update(cx, |field, cx| {
            field.set(row.manifest.to_string_lossy().to_string(), cx)
        });
        self.preview_import(cx);
    }
    fn preview_import(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.manifest.read(cx).is_composing() {
            return;
        }
        if self.market.as_ref().is_some_and(|catalog| {
            self.market_repository.read(cx).value().trim() != catalog.repository
                && catalog.entries.iter().any(|entry| {
                    entry.manifest == std::path::Path::new(self.manifest.read(cx).value().trim())
                })
        }) {
            self.import_plan = None;
            self.message = "GitHub repository changed. Search again.".into();
            cx.notify();
            return;
        }
        let Some(settings) = &self.settings else {
            return;
        };
        let path = PathBuf::from(self.manifest.read(cx).value().trim());
        self.import_plan = None;
        self.import_repository = self.market.as_ref().and_then(|catalog| {
            catalog
                .entries
                .iter()
                .any(|entry| entry.manifest == path)
                .then(|| catalog.repository.clone())
        });
        let root = self.root.clone();
        let settings = settings.clone();
        self.busy = true;
        self.message = "Checking manifest and signature…".into();
        cx.notify();
        let selected = path.clone();
        let job = cx
            .background_executor()
            .spawn(async move { extensions::preview_import(&selected, &settings, &root) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if panel.manifest.read(cx).is_composing()
                    || std::path::Path::new(panel.manifest.read(cx).value().trim()) != path
                {
                    panel.message = "Manifest path changed. Preview again.".into();
                    cx.notify();
                    return;
                }
                match result {
                    Ok(plan) => {
                        panel.message = format!(
                            "{} · {} by {} v{} · {} · executable {} · arguments {:?} · {}",
                            if plan.signature_verified() {
                                "Manifest signature verified · binary unverified"
                            } else {
                                "Unsigned adapter"
                            },
                            plan.name,
                            plan.publisher,
                            plan.version,
                            if plan.replacing {
                                "update"
                            } else {
                                "new registration"
                            },
                            plan.executable.display(),
                            plan.arguments,
                            if plan.needs_reapproval {
                                "executable or arguments changed; approve again"
                            } else {
                                "no command change"
                            }
                        );
                        if let Some(source) = panel.import_repository.as_ref() {
                            if panel.market_repository.read(cx).value().trim() != source {
                                panel.message = "GitHub repository changed. Search again.".into();
                                cx.notify();
                                return;
                            }
                            panel
                                .message
                                .push_str(&format!(" · source github.com/{source}"));
                        }
                        panel.import_plan = Some((path, plan));
                    }
                    Err(error) => panel.message = error.to_string(),
                }

                cx.notify();
            });
        })
        .detach();
    }
    fn confirm_import(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.manifest.read(cx).is_composing() {
            return;
        }
        if self
            .import_repository
            .as_ref()
            .is_some_and(|source| self.market_repository.read(cx).value().trim() != source)
        {
            self.import_plan = None;
            self.message = "GitHub repository changed. Search again.".into();
            cx.notify();
            return;
        }
        let (Some(settings), Some((path, plan))) = (self.settings.clone(), self.import_plan.take())
        else {
            return;
        };
        if std::path::Path::new(self.manifest.read(cx).value().trim()) != path {
            self.message = "Manifest path changed. Preview again.".into();
            cx.notify();
            return;
        }
        self.busy = true;
        self.plan = None;
        self.registration = None;
        self.audit = None;
        self.message = "Rechecking reviewed manifest…".into();
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { extensions::apply_import(plan, &settings) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.message = match result {
                    Ok(()) => {
                        "Adapter manifest saved. Refresh to review it before any launch.".into()
                    }
                    Err(e) => e.to_string(),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn export_manifest(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.manifest.read(cx).is_composing() {
            return;
        }
        let (Some(settings), Some(index)) = (&self.settings, self.selected) else {
            return;
        };
        let Some(tool) = self.tools.get(index) else {
            return;
        };
        self.message = match extensions::export_manifest(
            settings,
            &tool.name,
            PathBuf::from(self.manifest.read(cx).value().trim()).as_path(),
        ) {
            Ok(()) => "Unsigned manifest exported without credentials".into(),
            Err(error) => error.to_string(),
        };
        cx.notify();
    }
}

impl Render for Extensions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(plan) = &self.plan {
            let (explanation, action) = if plan.is_pixel_comparison() {
                (
                    "Review both PNGs. Craft Anything will receive temporary copies.",
                    "Run comparison",
                )
            } else if plan.is_mcp_discovery() {
                (
                    "Starts the server to list tools only. No tool is called. The request is logged locally.",
                    "Start and list tools",
                )
            } else if plan.is_discovery() {
                (
                    "Runs the program to check its available features.",
                    "Check features",
                )
            } else {
                (
                    "Review the executable and arguments before running.",
                    "Launch now",
                )
            };
            return div()
                .id("launch-review")
                .size_full()
                .overflow_y_scroll()
                .p_6()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_lg()
                        .text_color(rgb(MINT))
                        .child(super::locale::tr("Confirm external process")),
                )
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(super::locale::tr(explanation)),
                )
                .child(format!(
                    "{} · {} · {:016x}",
                    super::locale::tr(if self.origin == Origin::Workflow {
                        "Workflow"
                    } else {
                        "User"
                    }),
                    plan.name,
                    plan.target_id()
                ))
                .child(
                    div()
                        .flex_none()
                        .p_3()
                        .border_1()
                        .border_color(rgb(EDGE))
                        .rounded_md()
                        .font_family(if cfg!(target_os = "macos") {
                            "Menlo"
                        } else {
                            "monospace"
                        })
                        .text_sm()
                        .child(plan.summary.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap_2()
                        .child(
                            button("Cancel")
                                .on_click(cx.listener(|panel, _, _, cx| panel.cancel_launch(cx))),
                        )
                        .child(
                            button(action)
                                .on_click(cx.listener(|panel, _, _, cx| panel.launch(cx))),
                        ),
                );
        }
        if let Some(review) = &self.registration {
            return div().id("registration-review").size_full().overflow_y_scroll().p_6().flex().flex_col().gap_3()
                .child(div().text_color(rgb(MINT)).child(super::locale::tr("Review MCP registration")))
                .child(self.message.clone())
                .child(div().flex().flex_col().gap_2().p_3().border_1().border_color(rgb(EDGE))
                .child(review.description())
                .child(super::locale::tr(if review.is_update(){"Updates the saved digest for all projects. Verify the publisher first."}else{"This adds one tool to your local Kitweft settings for all projects. Publisher not verified."}))
                .child(div().flex().gap_2()
                    .child(button(if review.is_update(){"Confirm new digest"}else{"Confirm MCP registration"}).on_click(cx.listener(|s,_,_,cx|s.confirm_server(cx))))
                    .child(button("Cancel").on_click(cx.listener(|s,_,_,cx|{s.registration=None;s.message.clear();cx.notify();})))));
        }
        let mut page = div()
            .id("extensions")
            .size_full()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_lg()
                            .text_color(rgb(MINT))
                            .child(super::locale::tr("External tools")),
                    )
                    .child(
                        button("Refresh")
                            .on_click(cx.listener(|panel, _, _, cx| panel.refresh(cx))),
                    )
                    .child(
                        button("Audit MCP settings")
                            .on_click(cx.listener(|s, _, _, cx| s.audit_settings(cx))),
                    )
                    .child(
                        button(if self.activity.is_some() {
                            "Hide activity"
                        } else {
                            "Tool activity"
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.toggle_activity(cx))),
                    )
                    .when(self.audit.is_some(), |row| {
                        row.child(button("Hide report").on_click(cx.listener(|s, _, _, cx| {
                            if s.busy {
                                return;
                            }
                            s.registration = None;
                            s.audit = None;
                            cx.notify();
                        })))
                    }),
            )
            .when_some(self.activity.as_ref(), |d, rows| {
                d.child(
                    div()
                        .id("tool-activity")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .text_sm()
                        .when(rows.is_empty(), |d| {
                            d.child(super::locale::tr("No confirmed tool requests"))
                        })
                        .children(rows.iter().map(|row| div().py_1().child(row.clone()))),
                )
            })
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(self.message.clone()),
            );
        if let Some(findings) = &self.audit {
            for (index, row) in findings.iter().enumerate() {
                let mut section = div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_t_1()
                    .border_color(rgb(EDGE))
                    .pt_2()
                    .child(
                        div()
                            .text_color(rgb(MINT))
                            .child(format!("{} · {}", row.source, row.name)),
                    );
                for note in &row.notes {
                    section = section.child(div().text_sm().child(super::locale::tr(note)));
                }
                if row.can_review && !self.busy {
                    let name = row.name.clone();
                    section = section.child(
                        button("Review MCP registration")
                            .id(("review-server", index))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.review_server(name.clone(), false, cx)
                            })),
                    );
                }
                page = page.child(section);
            }
        }
        page=page.child(div().text_sm().text_color(rgb(MUTED)).child(super::locale::tr("Only successful built-in actions are recorded. Paths, input, output, screen and custom commands are excluded. Each step needs confirmation.")));
        if let Some(recording) = &self.recording {
            page = page.child(format!(
                "{} · {} {}",
                if self.capturing {
                    super::locale::tr("Recording")
                } else {
                    super::locale::tr("Stopped")
                },
                recording.steps().len(),
                super::locale::tr("steps")
            ));
            for (i, step) in recording.steps().iter().enumerate() {
                page = page.child(format!("{}. {}", i + 1, step));
            }
        }
        if !self.busy {
            let mut controls = div().flex().flex_wrap().gap_2();
            if self.capturing {
                controls = controls.child(button("Stop recording").on_click(cx.listener(
                    |s, _, _, cx| {
                        s.capturing = false;
                        cx.notify();
                    },
                )));
            } else {
                controls = controls.child(
                    button(if self.recording.is_some() {
                        "Resume recording"
                    } else {
                        "Start recording"
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.recording.get_or_insert_with(Recording::default);
                        s.capturing = true;
                        cx.notify();
                    })),
                );
                if self.recording.is_some() {
                    controls = controls
                        .child(
                            button("Preview workflow").on_click(cx.listener(|s, _, _, cx| {
                                if let Some(steps) = &s.recording {
                                    match steps.draft() {
                                        Ok(document) => cx.emit(PrepareRecording(document)),
                                        Err(e) => {
                                            s.message = e;
                                            cx.notify();
                                        }
                                    }
                                }
                            })),
                        )
                        .child(
                            button("Discard recording").on_click(cx.listener(|s, _, _, cx| {
                                s.recording = None;
                                cx.notify();
                            })),
                        );
                }
            }
            page = page.child(controls);
        }
        for (index, row) in self.catalog.iter().enumerate() {
            let source = self
                .market
                .as_ref()
                .map(|catalog| catalog.repository.as_str())
                .unwrap_or("local");
            page = page.child(
                div()
                    .id(("catalog-entry", index))
                    .flex()
                    .gap_2()
                    .child(format!(
                        "{} · {} · v{} · {} · {}{}",
                        row.name,
                        row.publisher,
                        row.version,
                        source,
                        if row.verified_at_search {
                            "signature verified at search"
                        } else {
                            "signature unchecked"
                        },
                        if row.needs_reapproval {
                            " · command changed"
                        } else {
                            ""
                        }
                    ))
                    .child(
                        button("Review catalog item")
                            .id(("catalog-review", index))
                            .on_click(
                                cx.listener(move |panel, _, _, cx| panel.review_catalog(index, cx)),
                            ),
                    ),
            );
        }
        for (index, tool) in self.tools.iter().enumerate() {
            let state = if tool.executable.is_some() {
                super::locale::tr("Installed")
            } else {
                super::locale::tr("Unavailable")
            };
            page = page.child(
                div()
                    .id(("tool", index))
                    .flex()
                    .gap_3()
                    .items_center()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .child(div().flex_1().child(tool.name.clone()))
                    .child(div().text_color(rgb(MUTED)).child(state))
                    .child(
                        button("Select")
                            .on_click(cx.listener(move |panel, _, _, cx| panel.choose(index, cx))),
                    ),
            );
        }
        if let Some(index) = self
            .selected
            .and_then(|index| self.tools.get(index).map(|_| index))
        {
            let tool = &self.tools[index];
            let prompt = match tool.kind {
                Kind::Rea => super::locale::tr(
                    "REA discovery only. No analysis target or credentials are sent.",
                ),
                Kind::Unity => super::locale::tr(
                    "Open this project with the matching Unity Hub editor. Unity may run project code.",
                ),
                Kind::Docker | Kind::Compose => {
                    super::locale::tr("Local version or help only. No containers are started.")
                }
                Kind::Blender => super::locale::tr("Relative .blend file"),
                Kind::Custom(_) => super::locale::tr("Input for {input}"),
                Kind::ProjectMcp(_, None) | Kind::ManualMcp(_, None) => super::locale::tr(
                    "Legacy MCP registration · review the digest before discovery",
                ),
                Kind::ManualMcp(_, Some(_)) => {
                    super::locale::tr("Local MCP · discovery only · digest checked on preview")
                }
                Kind::ProjectMcp(_, Some(_)) => {
                    super::locale::tr("Project MCP · unsigned · digest checked on preview")
                }
                Kind::CraftAnything => {
                    super::locale::tr("Craft Anything CLI doctor checks the local installation")
                }
                _ => super::locale::tr("Open the selected workspace"),
            };
            page = page
                .child(div().mt_4().text_color(rgb(MINT)).child(tool.name.clone()))
                .child(div().text_color(rgb(MUTED)).child(prompt))
                .when(
                    matches!(tool.kind, Kind::Blender | Kind::Custom(_)),
                    |page| {
                        page.child(
                            div()
                                .flex_none()
                                .h(px(34.))
                                .bg(rgb(0x17232b))
                                .child(self.input.clone()),
                        )
                    },
                )
                .when(
                    tool.kind == Kind::CraftAnything && !self.capturing,
                    |page| {
                        page.child(
                            button("Compare two PNGs")
                                .on_click(cx.listener(move |s, _, _, cx| s.pick_pngs(index, cx))),
                        )
                    },
                )
                .when(
                    !matches!(
                        tool.kind,
                        Kind::Rea | Kind::ProjectMcp(..) | Kind::ManualMcp(..)
                    ),
                    |page| {
                        page.child(
                            button("Preview action")
                                .on_click(cx.listener(|panel, _, _, cx| panel.prepare(cx))),
                        )
                    },
                )
                .when(
                    matches!(
                        tool.kind,
                        Kind::Docker
                            | Kind::Compose
                            | Kind::CraftAnything
                            | Kind::Rea
                            | Kind::Custom(_)
                            | Kind::ProjectMcp(_, Some(_))
                            | Kind::ManualMcp(_, Some(_))
                    ),
                    |page| {
                        let mut row = div().flex().flex_wrap().gap_2();
                        for (label, mcp) in [
                            ("Preview capabilities", false),
                            ("Preview MCP discovery", true),
                        ] {
                            if (mcp && matches!(tool.kind, Kind::Docker | Kind::Compose))
                                || (!mcp
                                    && !matches!(
                                        tool.kind,
                                        Kind::CraftAnything | Kind::Docker | Kind::Compose
                                    ))
                            {
                                continue;
                            }
                            row = row.child(button(label).on_click(
                                cx.listener(move |s, _, _, cx| s.preview_discovery(index, mcp, cx)),
                            ));
                        }
                        page.child(row)
                    },
                )
                .when(
                    matches!(tool.kind, Kind::ProjectMcp(..) | Kind::ManualMcp(..)),
                    |page| {
                        let name = tool.name.clone();
                        page.child(button("Review MCP digest").on_click(
                            cx.listener(move |s, _, _, cx| s.review_server(name.clone(), true, cx)),
                        ))
                    },
                )
                .when(
                    matches!(
                        tool.kind,
                        Kind::Custom(_) | Kind::ProjectMcp(..) | Kind::ManualMcp(..)
                    ),
                    |page| {
                        page.child(
                            button("Remove registration")
                                .on_click(cx.listener(|panel, _, _, cx| panel.remove(cx))),
                        )
                    },
                );
        }
        page.when(!self.capturing,|page|page.child(self.figma_panel(cx))).child(
            div()
                .mt_5()
                .text_color(rgb(MINT))
                .child(super::locale::tr("Register executable")),
        )
        .child(
            div()
                .text_color(rgb(MUTED))
                .child(super::locale::tr("Name")),
        )
        .child(
            div()
                .flex_none()
                .h(px(34.))
                .bg(rgb(0x17232b))
                .child(self.name.clone()),
        )
        .child(
            div()
                .text_color(rgb(MUTED))
                .flex().items_center().gap_2().child(super::locale::tr("Absolute executable path"))
                .child(button("Choose executable").on_click(cx.listener(|s,_,_,cx|s.pick_executable(cx)))),
        )
        .child(
            div()
                .flex_none()
                .h(px(34.))
                .bg(rgb(0x17232b))
                .child(self.program.clone()),
        )
        .child(div().text_color(rgb(MUTED)).child(super::locale::tr(
            "Optional arguments · one per line or a JSON array",
        )))
        .child(
            div()
                .flex_none()
                .h(px(54.))
                .bg(rgb(0x17232b))
                .child(self.arguments.clone()),
        )
        .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Local stdio MCP · check before registration, then select the server and preview discovery. Servers run with your OS permissions.")))
        .child(button("Check MCP settings").on_click(cx.listener(|panel,_,_,cx|panel.inspect_mcp(cx))))
        .child(button("Review MCP registration").on_click(cx.listener(|panel,_,_,cx|panel.review_manual_server(cx))))
        .child(button("Register as general tool").on_click(cx.listener(|panel, _, _, cx| panel.register(cx))))
        .child(self.adapter_authoring(cx))
        .child(
            div()
                .mt_4()
                .text_color(rgb(MINT))
                .child(super::locale::tr("Local extension catalog")),
        )
        .child(div().text_color(rgb(MUTED)).child(super::locale::tr(
            "Local JSON manifests · no network or automatic install",
        )))
        .child(
            div()
                .text_color(rgb(MUTED))
                .child(super::locale::tr("Catalog folder")),
        )
        .child(
            div()
                .flex_none()
                .h(px(34.))
                .bg(rgb(0x17232b))
                .child(self.catalog_dir.clone()),
        )
        .child(
            div()
                .text_color(rgb(MUTED))
                .child(super::locale::tr("Search by name, publisher or version")),
        )
        .child(
            div()
                .flex_none()
                .h(px(34.))
                .bg(rgb(0x17232b))
                .child(self.catalog_query.clone()),
        )
        .child(
            button("Search local catalog")
                .on_click(cx.listener(|panel, _, _, cx| panel.browse_catalog(cx))),
        )
        .child(div().mt_4().text_color(rgb(MINT)).child(super::locale::tr("GitHub extension catalog")))
        .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Trusted owner/repository · explicit search only")))
        .child(div().flex_none().h(px(34.)).bg(rgb(0x17232b)).child(self.market_repository.clone()))
        .child(button("Search GitHub catalog").on_click(cx.listener(|panel, _, _, cx| panel.browse_market(cx))))
        .child(
            div()
                .mt_4()
                .text_color(rgb(MINT))
                .child(super::locale::tr("Adapter manifest")),
        )
        .child(div().text_color(rgb(MUTED)).child(super::locale::tr(
            "Absolute JSON file path for import or new export",
        )))
        .child(
            div()
                .flex_none()
                .h(px(34.))
                .bg(rgb(0x17232b))
                .child(self.manifest.clone()),
        )
        .when_some(self.proposal.as_ref(),|page,proposal|{
            page.child(div().id("adapter-draft-review").max_h(px(180.)).overflow_y_scroll().child(proposal.description()))
                .child(super::locale::tr("New absolute path ending in .kitweft.json"))
                .child(div().flex().flex_wrap().gap_2().child(button("Save adapter draft").on_click(cx.listener(|p,_,_,cx|p.save_proposal(cx))))
                    .child(button("Discard adapter draft").on_click(cx.listener(|p,_,_,cx|{p.proposal=None;cx.notify();}))))
        })
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    button("Preview import")
                        .on_click(cx.listener(|panel, _, _, cx| panel.preview_import(cx))),
                )
                .when(self.import_plan.is_some(), |row| {
                    row.child(button("Cancel import review").on_click(cx.listener(|panel,_,_,cx|{
                        if !panel.busy {panel.import_plan=None;panel.import_repository=None;cx.notify();}
                    }))).child(
                        button("Confirm import or update")
                            .on_click(cx.listener(|panel, _, _, cx| panel.confirm_import(cx))),
                    )
                })
                .child(
                    button("Export selected")
                        .on_click(cx.listener(|panel, _, _, cx| panel.export_manifest(cx))),
                ),
        )
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Extensions {
    #[cfg(target_os = "macos")]
    pub(super) fn fixture_builtins(&mut self, step: u8, cx: &mut Context<Self>) {
        use kitweft_core::policy::{Action, Actor, Rules};
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
            .canonicalize()
            .unwrap();
        let temp = std::env::temp_dir().canonicalize().unwrap();
        assert_eq!(home, temp.parent().unwrap().join("home"));
        assert!(self.root.starts_with(&temp));
        if step == 0 {
            let link = "https://www.figma.com/design/ABC1234/Sample?node-id=2-4&t=omit";
            self.figma_url
                .update(cx, |field, cx| field.set(link.into(), cx));
            self.review_figma(cx);
            let review = self.figma_link.take().unwrap();
            let blocked = Rules::load(&self.root)
                .unwrap()
                .toggle_for(Actor::Extension, Action::Transfer)
                .unwrap();
            assert!(
                review
                    .request(&self.root, link, |_| panic!("blocked link"))
                    .is_err()
            );
            blocked
                .toggle_for(Actor::Extension, Action::Transfer)
                .unwrap();
            let mut handed = None;
            assert!(
                review
                    .request(&self.root, link, |url| handed = Some(url.to_owned()))
                    .unwrap()
            );
            assert_eq!(
                handed.as_deref(),
                Some("https://www.figma.com/design/ABC1234?node-id=2-4")
            );
            assert!(
                activity::recent(&self.root)
                    .unwrap()
                    .iter()
                    .all(|s| !s.contains("ABC1234") && !s.contains("omit"))
            );
            println!(
                "PASS Figma safe handoff, permission withdrawal and private receipt without opening a URL"
            );
            std::fs::create_dir(self.root.join("Assets")).unwrap();
            std::fs::create_dir(self.root.join("ProjectSettings")).unwrap();
            std::fs::write(
                self.root.join("ProjectSettings/ProjectVersion.txt"),
                "m_EditorVersion: 6000.3.27f1\n",
            )
            .unwrap();
            self.refresh(cx);
            self.choose(
                self.tools
                    .iter()
                    .position(|tool| tool.kind == Kind::Unity)
                    .unwrap(),
                cx,
            );
            self.prepare(cx);
            let plan = self.plan.take().expect(&self.message);
            assert!(plan.summary.contains("6000.3.27f1"));
            assert_eq!(plan.arguments[0], "-projectPath");
            std::fs::create_dir(self.root.join("Temp")).unwrap();
            std::fs::write(self.root.join("Temp/UnityLockfile"), "locked").unwrap();
            self.prepare(cx);
            assert!(self.plan.is_none());
            println!("PASS installed Unity exact version preview and lock rejection, no launch");
        }
        if step > 0 {
            let label = if step <= 2 {
                "Docker CLI"
            } else {
                "Docker Compose"
            };
            assert!(self.message.starts_with(label), "{}", self.message);
            println!("PASS {}", self.message);
        }
        if step < 4 {
            let kind = if step < 2 {
                Kind::Docker
            } else {
                Kind::Compose
            };
            let index = self
                .tools
                .iter()
                .position(|tool| tool.kind == kind)
                .unwrap();
            self.choose(index, cx);
            if step.is_multiple_of(2) {
                self.prepare(cx);
            } else {
                self.plan =
                    Some(extensions::prepare_capabilities(&self.root, &self.tools[index]).unwrap());
            }
            assert!(self.plan.is_some(), "{}", self.message);
            self.launch(cx);
            assert!(self.busy);
        }
    }
    #[cfg(unix)]
    pub(super) fn fixture_author(&mut self, step: u8, cx: &mut Context<Self>) -> Brief {
        use std::os::unix::fs::PermissionsExt;
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
            .canonicalize()
            .unwrap();
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        assert_eq!(home, tmp.parent().unwrap().join("home"));
        assert!(self.root.starts_with(&tmp));
        let exe = self.root.with_extension("tools").join("demo-tool");
        let output = self.root.join("demo.kitweft.json");
        match step {
            0 => {
                std::fs::create_dir(exe.parent().unwrap()).unwrap();
                std::fs::write(
                    &exe,
                    "#!/bin/sh\ntouch \"$(dirname \"$0\")/UNEXPECTED_EXECUTION\"\n",
                )
                .unwrap();
                std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
                for (input, text) in [
                    (&self.name, "Demo"),
                    (&self.program, exe.to_str().unwrap()),
                    (&self.docs_url, "https://example.org/docs"),
                    (&self.examples, "demo-tool open FILE"),
                    (&self.intent, "open file"),
                    (&self.manifest, output.to_str().unwrap()),
                ] {
                    input.update(cx, |f, cx| f.set(text.into(), cx));
                }
                self.request_adapter(cx);
            }
            1 => {
                assert!(self.proposal.is_some(), "{}", self.message);
                assert!(!output.exists());
                use kitweft_core::policy::{Action, Actor, Rules};
                let rules = Rules::load(&self.root)
                    .unwrap()
                    .toggle_for(Actor::Extension, Action::Transfer)
                    .unwrap();
                assert!(
                    self.proposal
                        .as_ref()
                        .unwrap()
                        .save(&self.root, &output)
                        .is_err()
                );
                assert!(!output.exists());
                rules
                    .toggle_for(Actor::Extension, Action::Transfer)
                    .unwrap();
                self.save_proposal(cx);
                assert!(output.is_file(), "{}", self.message);
                assert!(!self.settings.as_ref().unwrap().exists());
                assert!(!exe.with_file_name("UNEXPECTED_EXECUTION").exists());
                self.preview_import(cx);
            }
            2 => {
                let (_, plan) = self.import_plan.as_ref().expect(&self.message);
                assert_eq!(plan.arguments, ["open", "{input}"]);
                assert!(!self.settings.as_ref().unwrap().exists());
                let next = self.root.join("other.kitweft.json");
                let brief = self.adapter_brief(cx).unwrap();
                self.receive_proposal(
                    &brief,
                    r#"{"example":"demo-tool open FILE","arguments":["open","{input}"]}"#,
                    cx,
                );
                self.manifest
                    .update(cx, |f, cx| f.set(next.display().to_string(), cx));
                self.save_proposal(cx);
                assert!(self.import_plan.is_some() && !next.exists());
                assert!(!exe.with_file_name("UNEXPECTED_EXECUTION").exists());
            }
            _ => unreachable!(),
        }
        self.adapter_brief(cx).unwrap()
    }
    #[cfg(unix)]
    pub(super) fn fixture_activity(&mut self, step: usize, cx: &mut Context<Self>) {
        use kitweft_core::policy::{Action, Actor, Rules};
        match step {
            0 => {
                let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                    .canonicalize()
                    .unwrap();
                let temp = std::env::temp_dir().canonicalize().unwrap();
                assert_eq!(home, temp.parent().unwrap().join("home"));
                assert!(self.root.starts_with(&temp));
                let settings = self.settings.as_ref().unwrap();
                assert!(settings.starts_with(&home));
                extensions::register(
                    settings,
                    &self.root,
                    "Local fixture",
                    std::path::Path::new("/usr/bin/true"),
                    &["private-argument".into()],
                )
                .unwrap();
                self.refresh(cx);
                let i = self
                    .tools
                    .iter()
                    .position(|t| t.name == "Local fixture")
                    .unwrap();
                self.choose(i, cx);
                self.prepare(cx);
                assert!(self.plan.is_some(), "{}", self.message);
                Rules::load(&self.root)
                    .unwrap()
                    .toggle_for(Actor::User, Action::Transfer)
                    .unwrap();
                self.launch(cx);
            }
            1 => {
                assert!(self.message.contains("blocked"), "{}", self.message);
                Rules::load(&self.root)
                    .unwrap()
                    .toggle_for(Actor::User, Action::Transfer)
                    .unwrap();
                self.prepare(cx);
                self.origin = Origin::Workflow;
                Rules::load(&self.root)
                    .unwrap()
                    .toggle_for(Actor::Automation, Action::Transfer)
                    .unwrap();
                self.launch(cx);
            }
            2 => {
                assert_eq!(self.origin, Origin::Direct);
                assert!(self.message.contains("blocked"), "{}", self.message);
                self.prepare(cx);
                self.launch(cx);
            }
            3 => self.toggle_activity(cx),
            _ => {
                let log = self.activity.as_ref().unwrap();
                assert_eq!(log.len(), 3);
                assert!(
                    log[1].contains("Workflow")
                        && !log[0].contains("Workflow")
                        && log[2].ends_with("blocked before launch")
                );
                assert!(log[0].ends_with("started") && log[1].ends_with("blocked before launch"));
                assert!(log.iter().all(|r| !r.contains("private-argument")
                    && !r.contains("Local fixture")
                    && !r.contains("/usr/bin")));
            }
        }
    }
    #[cfg(target_os = "macos")]
    pub(super) fn fixture_png_selection(&mut self, step: usize, cx: &mut Context<Self>) {
        let index = self
            .tools
            .iter()
            .position(|tool| tool.kind == Kind::CraftAnything)
            .unwrap();
        let paths = vec![self.root.join("before.png"), self.root.join("after.png")];
        let activity = || activity::recent(&self.root).unwrap();
        match step {
            0 => {
                self.choose(index, cx);
                self.review_png_selection(index, vec![paths[0].clone()], cx);
                assert!(self.plan.is_none() && !self.busy);
                self.review_png_selection(index, paths, cx);
            }
            1 => {
                assert!(self.plan.as_ref().unwrap().is_pixel_comparison());
                self.cancel_launch(cx);
                self.launch(cx);
                assert!(activity::recent(&self.root).unwrap().is_empty());
                self.review_png_selection(index, paths, cx);
            }
            2 | 4 => {
                let plan = self.plan.as_ref().expect(&self.message);
                assert!(plan.is_pixel_comparison());
                assert_eq!(
                    kitweft_core::updates::digest(&plan.executable).unwrap(),
                    "169d93455a28abafdf906a7e43184becea27dd8060dbd849e6c4ea92d5a1b7d2"
                );
                if step == 2 {
                    std::fs::copy(&paths[0], &paths[1]).unwrap();
                }
                self.launch(cx);
            }
            3 => {
                let rows = activity();
                assert_eq!(rows.len(), 1);
                assert!(rows[0].ends_with("PNG comparison · blocked before launch"));
                let home = PathBuf::from(std::env::var_os("HOME").unwrap());
                std::fs::copy(home.join("after.png"), &paths[1]).unwrap();
                self.review_png_selection(index, paths, cx);
            }
            _ => {
                assert!(
                    self.message.contains("239487 / 4464640"),
                    "{}",
                    self.message
                );
                let rows = activity();
                assert_eq!(rows.len(), 2);
                assert!(rows[0].ends_with("PNG comparison · report received"));
                assert!(self.plan.is_none());
            }
        }
    }

    pub(super) fn check_cancelled_launch(&mut self, cx: &mut Context<Self>) {
        assert!(self.plan.is_some());
        self.cancel_launch(cx);
        self.launch(cx);
        assert!(self.plan.is_none() && !self.busy && self.origin == Origin::Direct);
    }

    pub(super) fn test_registration_step(&mut self, step: u8, cx: &mut Context<Self>) {
        match step {
            0 => {
                self.settings = Some(self.root.join("fixture-settings.json"));
                self.audit_settings(cx);
            }
            1 => {
                let rows = self.audit.as_ref().unwrap();
                assert_eq!(rows.iter().filter(|row| row.can_review).count(), 1);
                self.review_server("Example".into(), false, cx);
            }
            2 => {
                assert!(
                    self.registration.as_ref().is_some_and(
                        |r| r.name() == "Example" && r.description().contains("SHA-256")
                    ),
                    "{}",
                    self.message
                );
                assert!(!self.settings.as_ref().unwrap().exists());
                self.confirm_server(cx);
            }
            3 => {
                assert!(
                    self.tools.iter().any(|t| t.name == "Example"
                        && matches!(&t.kind,Kind::ProjectMcp(_,Some(pin)) if pin.len()==64)),
                    "{}",
                    self.message
                );
                assert!(!self.tools.iter().any(|t| t.name == "Private"));
                assert!(self.plan.is_none() && self.registration.is_none());
                self.audit_settings(cx);
            }
            4 => {
                let index = self.tools.iter().position(|t| t.name == "Example").unwrap();
                self.choose(index, cx);
                self.preview_discovery(index, true, cx);
            }
            5 => {
                let index = self.selected.unwrap();
                assert!(
                    self.plan
                        .as_ref()
                        .is_some_and(|p| p.summary.contains("SHA-256"))
                );
                self.preview_discovery(index, true, cx);
                self.tools[index].name = "Different tool".into();
            }
            6 => {
                assert!(self.plan.is_none());
                assert_eq!(
                    self.message,
                    super::locale::tr("Tool changed. Preview again.")
                );
                let index = self.selected.unwrap();
                self.tools[index].name = "Example".into();
                self.preview_discovery(index, true, cx);
            }
            8 => {
                let file = self.settings.as_ref().unwrap();
                assert_eq!(*file, self.root.join("fixture-settings.json"));
                let mut data: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
                data["tools"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("executableSha256")
                    .unwrap();
                std::fs::write(file, data.to_string()).unwrap();
                self.refresh(cx);
                let index = self.tools.iter().position(|t| t.name == "Example").unwrap();
                assert!(matches!(self.tools[index].kind, Kind::ProjectMcp(_, None)));
                self.choose(index, cx);
                self.review_server("Example".into(), true, cx);
            }
            9 => {
                let review = self.registration.as_ref().expect("digest review missing");
                assert!(review.is_update() && review.description().contains("Previous SHA-256"));
                self.confirm_server(cx);
            }
            10 => {
                assert!(
                    self.tools.iter().any(|tool| tool.name == "Example"
                        && matches!(&tool.kind,Kind::ProjectMcp(_,Some(pin)) if pin.len()==64)),
                    "{}",
                    self.message
                );
                assert!(self.plan.is_none() && self.registration.is_none());
                let program = std::env::current_exe().unwrap();
                self.program.update(cx, |input, cx| {
                    input.set(program.to_str().unwrap().to_owned(), cx)
                });
                self.name
                    .update(cx, |input, cx| input.set("Local example".into(), cx));
                self.arguments.update(cx, |input, cx| {
                    input.set("--stdio\nfolder with spaces".into(), cx)
                });
                self.inspect_mcp(cx);
                assert!(
                    self.message.starts_with(super::locale::tr(
                        "Static checks passed. Nothing ran. Verify the publisher before launch."
                    )),
                    "{}",
                    self.message
                );
                self.register(cx);
                let tool = &self.tools[self.selected.expect("new registration selected")];
                assert_eq!(tool.name, "Local example");
                assert!(
                    matches!(&tool.kind,Kind::Custom(args) if args==&["--stdio","folder with spaces"])
                );
                assert!(self.plan.is_none() && !self.busy);
                self.name
                    .update(cx, |input, cx| input.set("Pinned example".into(), cx));
                self.review_manual_server(cx);
            }
            11 => {
                let review = self.registration.as_ref().expect("manual review missing");
                assert_eq!(review.name(), "Pinned example");
                assert!(review.description().contains("SHA-256"));
                assert!(!self.tools.iter().any(|t| t.name == "Pinned example"));
                assert!(self.reviewing());
                let saved = self.saved_selection().unwrap();
                assert!(self.restore_selection(saved, cx).is_err());
                assert!(self.review_recorded(&Kind::CraftAnything, cx).is_err());
                assert_eq!(self.registration.as_ref().unwrap().name(), "Pinned example");
                self.confirm_server(cx);
            }
            12 => {
                let tool = &self.tools[self.selected.expect("manual server selected")];
                assert_eq!(tool.name, "Pinned example");
                assert!(
                    matches!(&tool.kind,Kind::ManualMcp(args,Some(pin)) if pin.len()==64 && args==&["--stdio","folder with spaces"])
                );
                assert!(self.plan.is_none() && self.registration.is_none());
                assert!(extensions::prepare(&self.root, tool, "").is_err());
                self.preview_discovery(self.selected.unwrap(), true, cx);
            }
            13 => {
                assert!(self.reviewing());
                self.check_cancelled_launch(cx);
                assert!(!self.reviewing());
                let key = self.saved_selection().unwrap();
                self.restore_selection(key, cx).unwrap();
                assert!(!self.reviewing() && !self.busy);
            }
            _ => {
                assert!(
                    self.plan
                        .as_ref()
                        .is_some_and(|p| p.summary.contains("SHA-256")),
                    "{}",
                    self.message
                );
                let rows = self.audit.as_ref().unwrap();
                assert!(rows.iter().all(|r| !r.can_review));
                assert!(rows.iter().any(|r| r.name == "Example"
                    && r.source == ".mcp.json"
                    && r.notes.iter().any(|n| n.contains("already uses"))));
            }
        }
    }
}
