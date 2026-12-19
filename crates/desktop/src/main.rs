mod agent;
mod appearance;
mod backups;
mod debugger;
mod dock;
mod editor_tools;
mod environment;
mod extensions;
mod git_ops;
mod history;
mod home;
mod inline_edit;
mod input;
mod integrate;
mod inventory;
mod large_file;
mod launcher;
mod locale;
use kitweft_core::layout::{self, Explorer};
mod ide_bridge;
mod ide_selection;
mod memory;
mod mission;
mod monitor;
mod palette;
mod permissions;
mod profiles;
mod projects;
mod provider_icon;
mod providers;
mod recovery;
mod release_assets;
mod remote_panel;
mod semantic;
mod service_chain;
mod shared;
mod shell;
mod source;
mod triggers;
mod updates;
mod usage;
mod vault;
mod windows;
mod workflow;
mod worktrees;

use gpui::{prelude::*, *};
use input::TextInput;
use kitweft_core::{document::Document, git, project, session};
use std::path::{Path, PathBuf};

const MINT: u32 = 0x70e4c1;
const MUTED: u32 = 0x97a5b6;
const EDGE: u32 = 0x29313c;
actions!(kitweft, [Save, Open, Next, Previous, Find]);

fn label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Pane {
    Overview,
    Semantic,
    Appearance,
    Recovery,
    ServiceChains,
    ReleaseAssets,
    IdeBridge,
    Profiles,
    Large,
    Permissions,
    Inventory,
    Updates,
    Memory,
    Debugger,
    Shared,
    Triggers,
    Vault,
    Integration,
    GitOps,
    Monitor,
    Usage,
    Extensions,
    Control,
    Files,
    Projects,
    Source,
    Remote,
    Providers,
    Worktrees,
    Environment,
    Workflow,
    History,
    Backups,
}

const TOOLS: &[(Pane, &str)] = &[
    (Pane::Files, "Files"),
    (Pane::Overview, "Project overview"),
    (Pane::Recovery, "Workspace return"),
    (Pane::Appearance, "Appearance"),
    (Pane::Semantic, "Semantic search"),
    (Pane::ServiceChains, "Service chains"),
    (Pane::ReleaseAssets, "Release downloads"),
    (Pane::IdeBridge, "IDE bridge"),
    (Pane::Profiles, "Service profiles"),
    (Pane::Permissions, "Permissions"),
    (Pane::Inventory, "Harness tools"),
    (Pane::Updates, "Updates"),
    (Pane::Memory, "AI handoffs"),
    (Pane::Debugger, "Debug"),
    (Pane::Shared, "Shared files"),
    (Pane::Triggers, "Triggers"),
    (Pane::Vault, "Secrets"),
    (Pane::Integration, "Integration"),
    (Pane::GitOps, "Merge & rebase"),
    (Pane::Monitor, "Processes"),
    (Pane::Usage, "AI usage"),
    (Pane::Extensions, "Extensions"),
    (Pane::Control, "Mission control"),
    (Pane::Projects, "Projects"),
    (Pane::Source, "Branches & commit"),
    (Pane::Remote, "Remotes & GitHub"),
    (Pane::Providers, "AI providers"),
    (Pane::Worktrees, "Worktrees"),
    (Pane::Environment, "Environment"),
    (Pane::Workflow, "Workflows"),
    (Pane::History, "History"),
    (Pane::Backups, "Backups"),
];

enum HarnessReport {
    Status,
    Handoff,
    Gates,
}

#[derive(Clone)]
enum LaunchReview {
    Profile(kitweft_core::profiles::Profile),
    Dependency(kitweft_core::environment::CommandReview),
    Manager(kitweft_core::environment::managers::Review),
}
impl LaunchReview {
    fn command(&self) -> &str {
        match self {
            Self::Profile(p) => &p.command,
            Self::Dependency(p) => p.command.command,
            Self::Manager(p) => p.command(),
        }
    }
    fn confirm(&self, root: &Path, script: &str) -> std::io::Result<()> {
        match self {
            Self::Profile(profile) => {
                let current = kitweft_core::profiles::Store::open(root)?.get(&profile.name)?;
                if current != *profile || current.command.trim() != script {
                    return Err(std::io::Error::other("Profile changed. Load it again."));
                }
                current.check_preconditions()
            }
            Self::Dependency(review) => review.confirm_launch(root, script),
            Self::Manager(review) => review.confirm_launch(root, script),
        }
    }
}

fn can_prepare(existing: &str, incoming: &str, bound: bool, composing: bool) -> bool {
    !composing && (existing.is_empty() || (!bound && existing == incoming))
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn draft_changes_cannot_be_discarded_or_rebound_by_handoff() {
    assert!(can_prepare("", "npm ci", true, false));
    assert!(can_prepare("npm ci", "npm ci", false, false));
    assert!(!can_prepare("npm ci", "npm ci", true, false));
    assert!(!can_prepare(
        "npm ci --ignore-scripts",
        "npm ci",
        false,
        false
    ));
    assert!(!can_prepare("", "npm ci", false, true));
}

struct Workspace {
    recovery: Result<session::ReturnSummary, String>,
    supervisors: Option<Result<kitweft_core::supervisor::Inventory, String>>,
    supervisor_scan: Option<Task<()>>,
    home_advanced: bool,
    saving_return: bool,
    return_history: Result<Vec<session::history::Entry>, String>,
    service_chains: Entity<service_chain::ServiceChains>,
    release_assets: Entity<release_assets::ReleaseAssets>,
    ide_bridge: Entity<ide_bridge::IdeBridge>,
    inline: Option<inline_edit::Edit>,
    appearance: Entity<appearance::Appearance>,
    semantic: semantic::Semantic,
    dock: Option<Pane>,
    explorer: Explorer,
    local_layout: bool,
    layout_key: &'static str,
    replace_layout: Option<(&'static str, layout::Preset, layout::Preset)>,
    large: Option<Entity<large_file::LargeFile>>,
    permissions: Entity<permissions::Permissions>,
    inventory: Entity<inventory::Inventory>,
    updates: Entity<updates::Updates>,
    memory: Entity<memory::Memory>,
    debugger: Entity<debugger::Debugger>,
    shared: Entity<shared::Shared>,
    triggers: Entity<triggers::Triggers>,
    vault: Entity<vault::Vault>,
    resolving: bool,
    integrate: Entity<integrate::Integration>,
    git_ops: Entity<git_ops::GitOps>,
    monitor: Entity<monitor::Monitor>,
    usage: Entity<usage::Usage>,
    extensions: Entity<extensions::Extensions>,
    mission: Entity<mission::Control>,
    pane: Pane,
    worktrees: Entity<worktrees::Worktrees>,
    environment: Entity<environment::Environment>,
    workflow: Entity<workflow::Workflow>,
    history: Entity<history::History>,
    backups: Entity<backups::Backups>,

    recent: Option<Vec<PathBuf>>,
    favorite_count: usize,
    recent_load: Option<Task<()>>,
    git_summary: Option<home::GitOverview>,
    git_available: bool,
    git_missing: bool,
    harness_status: String,
    harness_busy: bool,
    auto_budget: Option<Task<()>>,
    project_refresh: Option<Task<()>>,
    projects: Entity<projects::Projects>,
    source: Entity<source::Source>,
    remotes: Entity<remote_panel::Remotes>,
    providers: Entity<providers::Providers>,
    root: PathBuf,
    folder: PathBuf,
    full_path: bool,
    listing: project::Listing,
    folder_scan: Option<Task<()>>,
    title: String,
    lines: Vec<String>,
    changes: Vec<git::Change>,
    git_busy: bool,
    shells: Vec<Entity<shell::Shell>>,
    active_shell: Option<usize>,
    split_shell: Option<EntityId>,
    broadcast_selected: Vec<EntityId>,
    broadcast_preview: Option<(String, Vec<EntityId>, EntityId)>,
    agent: Option<Entity<agent::Agent>>,
    show_agent: bool,
    show_services: bool,
    service_command: Entity<TextInput>,
    service_profiles: Entity<profiles::Profiles>,
    launch_review: Option<LaunchReview>,
    profiles: Vec<&'static str>,
    document: Option<Document>,
    split_document: Option<PathBuf>,
    buffers: Vec<editor_tools::Buffer>,
    finding: bool,
    rename: Option<(u64, PathBuf, kitweft_core::lsp::Rename)>,
    completions: Vec<kitweft_core::lsp::Suggestion>,
    matches: Vec<kitweft_core::search::Hit>,
    search_index: Option<PathBuf>,
    commands: Entity<TextInput>,
    editor_tools_open: bool,
    palette_open: bool,
    work_collapsed: bool,
    palette_scroll: ScrollHandle,
    palette_selection: Option<(String, palette::Destination)>,
    previous_focus: Option<WeakFocusHandle>,
    stack_label: String,
    query: Entity<TextInput>,
    replacement: Entity<TextInput>,
    replacement_preview: Option<kitweft_core::search::Replacement>,
    searching: bool,
    checking: bool,
    diagnostics: Vec<(String, kitweft_core::ide_bridge::Diagnostic)>,

    input: Entity<TextInput>,
    notice: String,
    request: u64,
    focus: FocusHandle,
}

impl Workspace {
    fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let root = root.canonicalize().unwrap_or(root);
        let input = cx.new(|cx| TextInput::new(cx, "Code editor"));
        cx.observe(&input, |s: &mut Self, field, cx| {
            if let Some(message) = field.read(cx).edit_feedback() {
                s.notice = message.into();
            }
            s.track_test_input(&field, cx);
            if s.dirty(cx) {
                s.diagnostics.clear();
            }
            cx.notify()
        })
        .detach();
        let commands = cx.new(TextInput::palette);
        cx.observe(&commands, |s: &mut Self, input, cx| {
            if s.palette_selection
                .as_ref()
                .is_some_and(|(query, _)| query != input.read(cx).value())
            {
                s.palette_selection = None;
                s.palette_scroll.scroll_to_item(0);
            }
            cx.notify();
        })
        .detach();
        let projects = cx.new(projects::Projects::new);
        cx.subscribe(
            &projects,
            |s: &mut Self, _, event: &projects::OpenProject, cx| s.change_root(event.0.clone(), cx),
        )
        .detach();
        let worktrees = cx.new(|cx| worktrees::Worktrees::new(root.clone(), cx));
        cx.subscribe(
            &worktrees,
            |s: &mut Self, _, event: &worktrees::OpenTree, cx| s.change_root(event.0.clone(), cx),
        )
        .detach();
        cx.subscribe(
            &worktrees,
            |s: &mut Self, source, event: &worktrees::AssignEdit, cx| {
                if s.worktrees.entity_id() != source.entity_id() {
                    return;
                }
                s.show_tool(Pane::Control, cx);
                if s.pane == Pane::Control {
                    s.mission
                        .update(cx, |m, cx| m.set_edit_target(Some(&event.0), cx));
                }
            },
        )
        .detach();
        cx.subscribe(
            &worktrees,
            |s: &mut Self, source, event: &worktrees::PrepareOrder, cx| {
                if source.entity_id() != s.worktrees.entity_id() {
                    return;
                }
                s.show_tool(Pane::Integration, cx);
                if s.pane == Pane::Integration {
                    s.integrate
                        .update(cx, |panel, cx| panel.prepare_order(&event.0, &event.1, cx));
                }
            },
        )
        .detach();
        let environment = cx.new(|cx| environment::Environment::new(root.clone(), cx));
        cx.subscribe(
            &environment,
            |s: &mut Self, source, event: &environment::PrepareCommand, cx| {
                if source.entity_id() != s.environment.entity_id() || s.resolving {
                    return;
                }
                let field = s.service_command.read(cx);
                if !can_prepare(
                    field.value(),
                    event.0.command(),
                    s.launch_review.is_some(),
                    field.is_composing(),
                ) {
                    s.notice = "Clear the existing service command first.".into();
                } else {
                    s.service_command
                        .update(cx, |i, cx| i.set(event.0.command().into(), cx));
                    s.launch_review = Some(event.0.clone());
                    s.notice = "Review the prepared command before running.".into();
                }
                s.active_shell = None;
                s.sync_shell_split(cx);
                s.show_services = true;
                cx.notify();
            },
        )
        .detach();
        let vault = cx.new(|cx| vault::Vault::new(root.clone(), cx));
        cx.subscribe(
            &vault,
            |s: &mut Self, _, e: &vault::PrepareProfileLaunch, cx| s.run_private(e.0.clone(), cx),
        )
        .detach();
        let triggers = cx.new(|cx| triggers::Triggers::new(root.clone(), cx));
        let providers = cx.new(|cx| providers::Providers::new(root.clone(), cx));
        let claude_quota = providers.read(cx).claude_quota.clone();
        triggers::Triggers::watch(&triggers, &providers, cx);
        let service_profiles = cx.new(|cx| profiles::Profiles::new(root.clone(), cx));
        cx.subscribe(
            &service_profiles,
            |s: &mut Self, source, e: &profiles::PrepareService, cx| {
                if source.entity_id() != s.service_profiles.entity_id() || s.resolving {
                    return;
                }
                let field = s.service_command.read(cx);
                if !can_prepare(
                    field.value(),
                    &e.0.command,
                    s.launch_review.is_some(),
                    field.is_composing(),
                ) {
                    s.notice =
                        "Clear the current service draft before loading a saved profile.".into();
                } else {
                    s.service_command
                        .update(cx, |field, cx| field.set(e.0.command.clone(), cx));
                    s.launch_review = Some(LaunchReview::Profile(e.0.clone()));
                    s.notice = "Review the command before starting the saved profile.".into();
                }
                s.active_shell = None;
                s.sync_shell_split(cx);
                s.show_services = true;
                cx.notify();
            },
        )
        .detach();
        let mut this = Self {
            recovery: Err(String::new()),
            supervisors: None,
            supervisor_scan: None,
            home_advanced: false,
            saving_return: false,
            return_history: Ok(Vec::new()),
            service_chains: cx.new(|cx| service_chain::ServiceChains::new(root.clone(), cx)),
            release_assets: cx.new(|cx| release_assets::ReleaseAssets::new(root.clone(), cx)),
            ide_bridge: cx.new(|cx| ide_bridge::IdeBridge::new(root.clone(), cx)),
            inline: None,
            service_profiles,
            launch_review: None,
            appearance: cx.new(appearance::Appearance::new),
            semantic: semantic::Semantic::new(cx),
            dock: None,
            explorer: layout::load(&root).unwrap_or_default(),
            local_layout: false,
            layout_key: "A",
            replace_layout: None,
            large: None,
            permissions: cx.new(|cx| permissions::Permissions::new(root.clone(), cx)),
            inventory: cx.new(|cx| inventory::Inventory::new(root.clone(), cx)),
            updates: cx.new(|cx| updates::Updates::new(root.clone(), cx)),
            memory: cx.new(|cx| memory::Memory::new(root.clone(), cx)),
            debugger: cx.new(|cx| debugger::Debugger::new(root.clone(), cx)),
            shared: cx.new(|cx| shared::Shared::new(root.clone(), cx)),
            triggers,
            vault,
            resolving: false,
            integrate: cx.new(|cx| integrate::Integration::new(root.clone(), cx)),
            git_ops: cx.new(|cx| git_ops::GitOps::new(root.clone(), cx)),
            monitor: cx.new(|cx| monitor::Monitor::new(root.clone(), cx)),
            usage: cx.new(|cx| usage::Usage::new(root.clone(), claude_quota.clone(), cx)),
            extensions: cx.new(|cx| extensions::Extensions::new(root.clone(), cx)),
            mission: cx.new(|cx| mission::Control::new(root.clone(), claude_quota, cx)),
            worktrees,
            environment,
            workflow: cx.new(|cx| workflow::Workflow::new(root.clone(), cx)),
            history: cx.new(|cx| history::History::new(root.clone(), cx)),
            backups: cx.new(|cx| backups::Backups::new(root.clone(), cx)),

            pane: Pane::Files,
            recent: None,
            favorite_count: 0,
            recent_load: None,
            git_summary: None,
            git_available: false,
            git_missing: false,
            harness_status: String::new(),
            harness_busy: false,
            auto_budget: None,
            project_refresh: None,
            projects,
            source: cx.new(|cx| source::Source::new(root.clone(), cx)),
            providers,
            remotes: cx.new(|cx| remote_panel::Remotes::new(root.clone(), cx)),
            root: root.clone(),
            folder: root.clone(),
            full_path: false,
            listing: Default::default(),
            folder_scan: None,
            title: String::new(),
            lines: vec![],
            changes: vec![],
            git_busy: false,
            shells: Vec::new(),
            active_shell: None,
            split_shell: None,
            broadcast_selected: Vec::new(),
            broadcast_preview: None,
            agent: None,
            show_agent: false,
            show_services: false,
            service_command: cx.new(|cx| TextInput::command(cx, "Service command")),
            profiles: vec![],
            document: None,
            split_document: None,
            buffers: vec![],
            finding: false,
            rename: None,
            completions: vec![],
            matches: vec![],
            search_index: None,
            commands,
            editor_tools_open: false,
            palette_open: false,
            work_collapsed: false,
            palette_scroll: ScrollHandle::new(),
            palette_selection: None,
            previous_focus: None,
            stack_label: String::new(),
            query: cx.new(|cx| TextInput::new(cx, "Find")),
            replacement: cx.new(|cx| TextInput::new(cx, "Replace")),
            replacement_preview: None,
            searching: false,
            checking: false,
            diagnostics: vec![],

            input,
            notice: String::new(),
            request: 0,
            focus: cx.focus_handle(),
        };
        cx.subscribe(
            &this.remotes,
            |s: &mut Self, source, event: &remote_panel::PrepareIssue, cx| {
                if source.entity_id() != s.remotes.entity_id() {
                    return;
                }
                match s.mission.update(cx, |m, cx| m.prepare_issue(&event.0, cx)) {
                    Ok(()) => {
                        if s.pane == Pane::Remote
                            && !s.show_agent
                            && s.active_shell.is_none()
                            && !s.show_services
                        {
                            s.show_tool(Pane::Control, cx);
                        }
                        s.notice = "Issue copied to Mission control. No AI request sent.".into();
                    }
                    Err(e) => s.notice = e,
                }
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &this.memory,
            |s: &mut Self, source, e: &memory::PrepareNote, cx| {
                if source.entity_id() != s.memory.entity_id() {
                    return;
                }
                match s.providers.update(cx, |p, cx| p.prepare_note(&e.0, cx)) {
                    Ok(()) => {
                        s.show_tool(Pane::Providers, cx);
                        s.notice = "Note copied to an editable draft. No request sent.".into();
                    }
                    Err(e) => s.notice = e,
                }
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &this.memory,
            |s: &mut Self, source, e: &memory::AttachNote, cx| {
                if source.entity_id() != s.memory.entity_id() {
                    return;
                }
                match s
                    .mission
                    .update(cx, |m, cx| m.attach_note(Some(e.0.clone()), cx))
                {
                    Ok(()) => {
                        s.show_tool(Pane::Control, cx);
                        s.notice = "Note attached locally. No AI request sent.".into();
                    }
                    Err(e) => s.notice = e,
                }
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &this.inventory,
            |s: &mut Self, source, e: &inventory::AttachPackage, cx| {
                if source.entity_id() != s.inventory.entity_id() {
                    return;
                }
                match s
                    .mission
                    .update(cx, |m, cx| m.change_packages(Some(&e.0), cx))
                {
                    Ok(()) => {
                        s.show_tool(Pane::Control, cx);
                        s.notice = "Reference attached locally. No AI request sent.".into();
                    }
                    Err(e) => s.notice = e,
                }
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &this.remotes,
            |s: &mut Self, source, e: &remote_panel::PrepareCi, cx| {
                if source.entity_id() != s.remotes.entity_id() {
                    return;
                }
                match s.providers.update(cx, |panel, cx| {
                    panel.prepare_analysis("GitHub Actions", &e.0, cx)
                }) {
                    Ok(()) => {
                        s.show_tool(Pane::Providers, cx);
                        s.notice = "CI draft ready. No AI request sent.".into();
                    }
                    Err(e) => s.notice = e,
                }
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &this.source,
            |s: &mut Self, source, event: &source::PrepareFeedback, cx| {
                if source.entity_id() != s.source.entity_id() {
                    return;
                }
                match s.providers.update(cx, |panel, cx| {
                    panel.import_prompt(
                        event.0.clone(),
                        locale::tr("Review the Git snapshot and provider before sending"),
                        cx,
                    )
                }) {
                    Ok(()) => s.show_tool(Pane::Providers, cx),
                    Err(error) => s.notice = error,
                }
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &this.extensions,
            |s: &mut Self, source, event: &extensions::PrepareAdapter, cx| {
                if source.entity_id() != s.extensions.entity_id() {
                    return;
                }
                match s
                    .providers
                    .update(cx, |panel, cx| panel.prepare_adapter(&event.0, cx))
                {
                    Ok(()) => s.show_tool(Pane::Providers, cx),
                    Err(error) => s.notice = error,
                }
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &this.providers,
            |s: &mut Self, source, event: &memory::AnswerDraft, cx| {
                if source.entity_id() == s.providers.entity_id() {
                    s.draft_answer(event, cx)
                }
            },
        )
        .detach();
        cx.subscribe(
            &this.providers,
            |s: &mut Self, source, event: &providers::AdapterReply, cx| {
                if source.entity_id() != s.providers.entity_id() {
                    return;
                }
                s.show_tool(Pane::Extensions, cx);
                if s.pane == Pane::Extensions {
                    s.extensions.update(cx, |panel, cx| {
                        panel.receive_proposal(&event.0, &event.1, cx)
                    });
                }
            },
        )
        .detach();
        cx.subscribe(
            &this.extensions,
            |s: &mut Self, source, e: &extensions::PrepareRecording, cx| {
                if source.entity_id() != s.extensions.entity_id() {
                    return;
                }
                match s
                    .workflow
                    .update(cx, |flow, cx| flow.preview_recording(&e.0, cx))
                {
                    Ok(()) => s.show_tool(Pane::Workflow, cx),
                    Err(e) => s.notice = e,
                }
                cx.notify();
            },
        )
        .detach();
        cx.subscribe(
            &this.workflow,
            |s: &mut Self, source, e: &workflow::ReviewRecorded, cx| {
                if source.entity_id() != s.workflow.entity_id() {
                    return;
                }
                s.show_tool(Pane::Extensions, cx);
                if s.pane == Pane::Extensions {
                    s.notice = match s.extensions.update(cx, |p, cx| p.review_recorded(&e.0, cx)) {
                        Ok(()) => {
                            "Review the tool here. Return to Workflows to confirm the outcome."
                                .into()
                        }
                        Err(error) => error,
                    };
                    cx.notify();
                }
            },
        )
        .detach();
        cx.subscribe(
            &this.shared,
            |s: &mut Self, source, event: &shared::OpenRemote, cx| {
                if source.entity_id() == s.shared.entity_id() {
                    s.open_remote(event.0.clone(), cx);
                }
            },
        )
        .detach();
        cx.observe(&this.remotes, |_, _, cx| cx.notify()).detach();
        cx.observe(&this.providers, |_, _, cx| cx.notify()).detach();
        cx.subscribe(
            &this.mission,
            |s: &mut Self, source, event: &mission::CompareRoles, cx| {
                if s.mission.entity_id() != source.entity_id() {
                    return;
                }
                s.show_tool(Pane::Worktrees, cx);
                if s.pane == Pane::Worktrees {
                    s.worktrees
                        .update(cx, |panel, cx| panel.compare_roles(event.0.clone(), cx));
                }
            },
        )
        .detach();
        cx.observe(&this.mission, |_, _, cx| cx.notify()).detach();
        cx.observe(&this.workflow, |_, _, cx| cx.notify()).detach();
        this.scan_supervisors(cx);
        this.load_recent(cx);
        this.browse(root, cx);
        this.overview();
        this
    }

    fn change_root(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.can_switch(cx) {
            return;
        }
        if !path.is_dir() {
            self.notice = "Folder unavailable".into();
            cx.notify();
            return;
        }
        let request = self.request + 1;
        *self = Self::new(path, cx);
        self.request = request;
        cx.notify();
    }

    fn show_tool(&mut self, pane: Pane, cx: &mut Context<Self>) {
        if matches!(pane, Pane::Shared | Pane::Integration)
            && self.buffers.iter().any(|b| b.dirty(cx))
        {
            self.notice = "Save all tabs before sharing files or integrating branches.".into();
            cx.notify();
            return;
        }
        if self.integrate.read(cx).busy()
            || self.git_ops.read(cx).busy()
            || self.git_busy
            || self.source.read(cx).busy
            || self.remotes.read(cx).busy()
            || self.worktrees.read(cx).busy()
            || self.history.read(cx).busy()
        {
            self.notice = "Wait for the current Git operation.".into();
            cx.notify();
            return;
        }
        if !self.can_leave(cx) {
            return;
        }
        self.show_agent = false;
        self.show_services = false;
        self.active_shell = None;
        self.sync_shell_split(cx);
        self.project_refresh = None;
        if pane != Pane::Large {
            self.large = None;
        }
        if self.pane == Pane::Shared && pane != Pane::Shared {
            self.shared.update(cx, |panel, cx| panel.pause(cx));
        }
        if self.pane == Pane::Projects && pane != Pane::Projects {
            self.load_recent(cx);
        }
        self.pane = pane;
        if pane == Pane::Files {
            self.overview();
            self.browse(self.root.clone(), cx);
        } else if pane == Pane::IdeBridge {
            self.ide_bridge
                .update(cx, |panel, cx| panel.load_programs(cx));
        } else if pane == Pane::Memory {
            self.memory.update(cx, |m, cx| m.refresh(cx));
        } else if pane == Pane::Recovery {
            self.reload_return(cx);
        } else if pane == Pane::Source {
            let unsaved = self.buffers.iter().any(|b| b.dirty(cx));
            self.source.update(cx, |s, cx| s.sync_unsaved(unsaved, cx));
        } else if pane == Pane::Usage {
            self.usage.update(cx, |s, cx| {
                s.codex = self.agent.as_ref().map(|a| a.downgrade());
                s.load(false, cx)
            });
        } else if pane == Pane::Projects {
            self.projects
                .update(cx, |p, cx| p.scan(self.root.clone(), cx));
            self.project_refresh = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(
                            if kitweft_core::resources::limit(3) == 1 {
                                120
                            } else {
                                30
                            },
                        ))
                        .await;
                    if !this
                        .update(cx, |s, cx| {
                            if s.pane != Pane::Projects {
                                return false;
                            }
                            if !s.show_agent && s.active_shell.is_none() && !s.show_services {
                                s.projects.update(cx, |p, cx| p.refresh_if_idle(cx));
                            }
                            true
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    fn simple_home(&self) -> bool {
        self.pane == Pane::Files
            && !self.home_advanced
            && !self.show_agent
            && !self.show_services
            && self.shells.is_empty()
            && self.dock.is_none()
            && self.document.is_none()
            && self.lines.is_empty()
            && !self.searching
            && !self.editor_tools_open
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = appearance::current();
        let mut row = div()
            .id("modes")
            .overflow_x_scroll()
            .flex_none()
            .h(px(if theme.compact { 36. } else { 46. }))
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .bg(rgb(0x141c24))
            .opacity(f32::from(theme.opacity) / 100.);
        row = row.child(
            button("Commands")
                .flex_none()
                .on_click(cx.listener(|s, _, w, cx| s.toggle_palette(w, cx))),
        );
        if self.pane == Pane::Files {
            row = row.child(
                button(self.explorer.label())
                    .flex_none()
                    .on_click(cx.listener(|s, _, _, cx| {
                        if s.local_layout {
                            s.explorer = s.explorer.next();
                            s.notice = "Window layout changed. Save the preset to keep it.".into();
                            cx.notify();
                            return;
                        }
                        match layout::cycle(&s.root, s.explorer) {
                            Ok(next) => {
                                s.explorer = next;
                                s.notice = "Explorer layout saved for this workspace".into();
                            }
                            Err(e) => s.notice = e.to_string(),
                        }
                        cx.notify();
                    })),
            );
        }
        for &(pane, name) in TOOLS {
            if !matches!(
                pane,
                Pane::Files
                    | Pane::Overview
                    | Pane::Projects
                    | Pane::Source
                    | Pane::Remote
                    | Pane::Control
                    | Pane::Workflow
            ) && pane != self.pane
            {
                continue;
            }
            row = row.child(
                button(name)
                    .flex_none()
                    .when(!self.show_agent && pane == self.pane, |b| {
                        b.text_color(rgb(appearance::accent(theme)))
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.pane == pane && !s.show_agent && pane == Pane::Files {
                            return;
                        }
                        s.show_tool(pane, cx)
                    })),
            );
        }
        row.when(self.pane.can_dock() && !self.show_agent, |row| {
            row.child(
                button("Dock beside editor").on_click(cx.listener(|s, _, _, cx| {
                    if s.pane.can_dock() {
                        if s.pane == Pane::Shared {
                            s.shared.update(cx, |panel, cx| panel.pause(cx));
                        }
                        s.dock = Some(s.pane);
                        s.pane = Pane::Files;
                        cx.notify();
                    }
                })),
            )
        })
    }

    fn select_hunks(&mut self, path: PathBuf, staged: bool, cx: &mut Context<Self>) {
        if self.git_busy || self.source.read(cx).busy || !self.can_leave(cx) {
            return;
        }
        if self.pane == Pane::Shared {
            self.shared.update(cx, |panel, cx| panel.pause(cx));
        }
        self.pane = Pane::Source;
        let unsaved = self.buffers.iter().any(|b| b.dirty(cx));
        self.source.update(cx, |s, cx| s.sync_unsaved(unsaved, cx));
        self.source
            .update(cx, |source, cx| source.hunks(path, staged, cx));
        cx.notify();
    }
    fn overview(&mut self) {
        self.split_document = None;
        self.title = "Workspace overview".into();
        self.document = None;
        self.lines.clear();
        self.changes.clear();
    }

    fn inspect_harness(&mut self, report: HarnessReport, cx: &mut Context<Self>) {
        if self.harness_busy {
            return;
        }
        self.harness_busy = true;
        self.harness_status = "Reading local harness…".into();
        let root = self.root.clone();
        let job_root = root.clone();
        let job = cx.background_executor().spawn(async move {
            match report {
                HarnessReport::Status => kitweft_core::harness::inspect(&job_root, false),
                HarnessReport::Handoff => kitweft_core::harness::inspect(&job_root, true),
                HarnessReport::Gates => kitweft_core::harness::gates(&job_root),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if s.root != root {
                    return;
                }
                s.harness_busy = false;
                s.harness_status = result.unwrap_or_else(|e| e.to_string());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remember(&mut self, cx: &mut Context<Self>) {
        if self.saving_return {
            return;
        }
        let root = self.root.clone();
        let document = self.document.as_ref().map(|doc| doc.path().to_owned());
        let count = |service: bool| {
            self.shells
                .iter()
                .filter(|tab| {
                    let shell = tab.read(cx);
                    shell.running() && shell.command.is_some() == service
                })
                .count()
        };
        let tool_selection = self.extensions.read(cx).saved_selection();
        let snapshot = session::ReturnSnapshot {
            tool_selection,
            codex_session: self.agent.as_ref().and_then(|a| a.read(cx).saved_session()),
            editor_tabs: kitweft_core::tab_restore::restore(&self.root)
                .ok()
                .and_then(|v| v.paths.len().try_into().ok()),
            services: (count(true) + usize::from(self.worktrees.read(cx).has_service()))
                .try_into()
                .ok(),
            terminals: count(false).try_into().ok(),
            ai_sessions: self.agent.as_ref().and_then(|a| a.read(cx).session_count()),
            external_tools: tool_selection.map(|_| 1),
        };
        let workspace = self.extensions.entity_id();
        self.saving_return = true;
        self.notice = "Saving workspace…".into();
        let job = cx.background_executor().spawn(async move {
            let result = session::state_file()
                .ok_or_else(|| std::io::Error::other("Missing user directory"))
                .and_then(|file| session::bookmark(&file, &root, document.as_deref()));
            match result {
                Err(e) => e.to_string(),
                Ok(()) => match session::return_file(&root)
                    .and_then(|path| session::remember_return(&path, &root, &snapshot))
                {
                    Ok(Some(e)) => format!("Workspace saved · history unavailable · {e}"),
                    Ok(None) => {
                        "Workspace saved · see Workspace return. No commands will restart.".into()
                    }
                    Err(e) => format!("Bookmark saved · return summary or history issue · {e}"),
                },
            }
        });
        cx.spawn(async move |this, cx| {
            let notice = job.await;
            let _ = this.update(cx, |s, cx| {
                if s.extensions.entity_id() != workspace {
                    return;
                }
                s.saving_return = false;
                s.notice = notice;
                if s.pane == Pane::Recovery || s.dock == Some(Pane::Recovery) {
                    s.reload_return(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn review_home(&mut self, cx: &mut Context<Self>) {
        self.providers
            .update(cx, |panel, cx| panel.review_draft(cx));
        if !self.providers.read(cx).reviewed(cx) {
            self.show_tool(Pane::Providers, cx);
        }
    }

    fn confirm_home(&mut self, cx: &mut Context<Self>) {
        if !self.providers.read(cx).reviewed(cx) {
            return;
        }
        self.show_tool(Pane::Providers, cx);
        if self.pane == Pane::Providers {
            self.providers
                .update(cx, |panel, cx| panel.confirm_review(cx));
        }
    }

    fn welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div()
            .id("home")
            .overflow_y_scroll()
            .p_8()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(MINT))
                    .child(locale::tr("LOCAL WORKSPACE")),
            )
            .child(
                div()
                    .text_3xl()
                    .font_weight(FontWeight::BOLD)
                    .child(label(&self.root)),
            )
            .when(self.dock != Some(Pane::Providers), |page| {
                let panel = self.providers.read(cx);
                let (selected, model) = panel.destination(cx);
                let reviewed = panel.reviewed(cx);
                let needs_model = selected == kitweft_core::adapters::Provider::Ollama && model.is_empty();
                page.child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_4()
                        .rounded_lg()
                        .bg(rgb(0x17222e))
                        .border_1()
                        .border_color(rgb(EDGE))
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
                                .child(locale::tr("What would you like to do?")),
                        )
                        .child(div().h(px(80.)).child(panel.home_draft()))
                        .child(div().flex().flex_wrap().gap_2().items_center()
                            .children(providers::CHOICES.iter().copied()
                                .map(|provider| panel.choice(provider)
                                    .on_click(cx.listener(move|s,_,_,cx|s.providers.update(cx,|p,cx|p.switch(provider,cx))))))
                        )
                        .when(panel.selection_is_temporary() && !needs_model, |d| d.child(div().text_sm().text_color(rgb(MUTED))
                            .child(locale::tr("Selection applies only to this window. Reopen the project to reload settings."))))
                        .when(needs_model, |d| {
                            let (models, status) = panel.local_choices();
                            d.child(div().flex().flex_wrap().items_center().gap_2()
                                .child(button("Find local models").on_click(cx.listener(|s,_,_,cx|s.providers.update(cx,|p,cx|p.list_models(cx)))))
                                .child(div().text_sm().text_color(rgb(MUTED)).child(status.to_owned())))
                                .when(!models.is_empty(), |d| d.child(providers::model_picker(models,cx,|s,model,cx|s.providers.update(cx,|p,cx|p.select_model(model,cx)))))
                        })
                        .when(reviewed, |d|d.child(div().text_sm().text_color(rgb(MINT))
                            .child(format!("{} {} · {}",selected.label(), model, locale::tr("Sending may incur charges. Confirm to send.")))))
                        .child(div().flex().flex_wrap().items_center().gap_2()
                            .when(!panel.selectable(selected), |d|d
                                .child(div().flex_1().text_sm().child(locale::tr("Tool not found. Choose another AI or refresh after installing it.")))
                                .child(button("Refresh tools").on_click(cx.listener(|s,_,_,cx|s.providers.update(cx,|p,cx|p.refresh_tools(cx))))))
                            .when(!reviewed && !needs_model && panel.selectable(selected), |d| d
                                .child(div().flex_1().text_sm().text_color(rgb(MUTED)).child(locale::tr("Choose an AI to review your message. Nothing is sent yet.")))
                                .child(button("Review your request").bg(rgb(0x275447))
                                    .on_click(cx.listener(|s,_,_,cx|s.review_home(cx)))))
                            .when(reviewed, |d|d
                                .child(button("Confirm send").bg(rgb(0x275447))
                                    .on_click(cx.listener(|s,_,_,cx|s.confirm_home(cx))))
                                .child(div().flex_1())
                                .child(button("Cancel").on_click(cx.listener(|s,_,_,cx|s.providers.update(cx,|p,cx|p.cancel_review(cx))))))),
                )
            })
            .when(
                self.supervisors.as_ref().is_some_and(|r| match r {
                    Err(_) => true,
                    Ok(i) => i.runs.iter().any(|(state, _)| state.running) || i.invalid > 0,
                }),
                |page| {
                    page.child(
                        button("Review background services")
                            .on_click(cx.listener(|s, _, _, cx| s.show_tool(Pane::Recovery, cx))),
                    )
                },
            )
            .when(self.git_missing, |page|page.child(self.git_setup(cx)))
            .child(self.attention(cx))
            .child(
                div().flex().child(
                    button(if self.home_advanced {
                        "Hide developer settings"
                    } else {
                        "Developer settings"
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.home_advanced = !s.home_advanced;
                        cx.notify();
                    })),
                ),
            )
            .when(self.home_advanced, |page| {
                page.child(div().text_color(rgb(MUTED)).child(self.stack_label.clone()))
                    .child(self.resource_controls(cx))
                    .child(
                        div()
                            .id("harness")
                            .flex()
                            .gap_2()
                            .child(
                                button("Harness status").on_click(cx.listener(|s, _, _, cx| {
                                    s.inspect_harness(HarnessReport::Status, cx)
                                })),
                            )
                            .child(button("Scope checks").on_click(cx.listener(|s, _, _, cx| {
                                s.inspect_harness(HarnessReport::Gates, cx)
                            })))
                            .child(button("Read handoff").on_click(cx.listener(|s, _, _, cx| {
                                s.inspect_harness(HarnessReport::Handoff, cx)
                            }))),
                    )
                    .when(!self.harness_status.is_empty(), |d| {
                        d.child(div().text_sm().child(self.harness_status.clone()))
                    })
            })
            .child(
                div()
                    .mt_5()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .child(locale::tr("Quick access")),
            );
        for file in self
            .listing
            .paths
            .iter()
            .skip(self.listing.directories)
            .take(5)
        {
            let name = label(file);
            let path = file.clone();
            page = page.child(
                div()
                    .id(SharedString::from(name.clone()))
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .tab_index(0)
                    .focus_visible(keyboard_focus)
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_2()
                    .hover(|d| d.bg(rgb(0x1b2630)))
                    .child(name)
                    .child(div().text_color(rgb(MINT)).child("↗"))
                    .on_click(cx.listener(move |s, _, w, cx| s.open_file(path.clone(), w, cx))),
            );
        }
        page.child(
            div()
                .mt_4()
                .text_sm()
                .text_color(rgb(MUTED))
                .child(locale::tr(if self.git_available {
                    "Select a file to edit. Git runs only when you choose Trust & inspect Git."
                } else {
                    "Select a file to edit."
                })),
        )
    }

    fn browse(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let initial = self.stack_label.is_empty();
        let job = cx.background_executor().spawn(async move {
            let path = folder.canonicalize()?;
            if !path.starts_with(&root) {
                return Err(std::io::Error::other("Outside workspace"));
            }
            let listing = project::listing(&path)?;
            let info = (initial || path == root).then(|| {
                let repo = root.join(".git").exists();
                (
                    repo,
                    repo && !git::installed(&root),
                    project::describe(&root),
                )
            });
            Ok((path, listing, info))
        });
        // Replacing this task drops the callback for the previous navigation.
        self.folder_scan = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.folder_scan = None;
                match result {
                    Ok((folder, listing, info)) => {
                        if let Some((git, missing, stack)) = info {
                            s.git_available = git && !missing;
                            s.git_missing = missing;
                            if !s.git_available {
                                s.git_summary = None;
                            }
                            s.stack_label = stack;
                        }
                        s.folder = folder;
                        s.listing = listing;
                    }
                    Err(e) => s.notice = e.to_string(),
                }
                cx.notify();
            });
        }));
        self.notice.clear();
        cx.notify();
    }

    fn dirty(&self, cx: &App) -> bool {
        self.document.as_ref().is_some_and(|doc| {
            self.input.read(cx).value() != doc.text() || self.input.read(cx).is_composing()
        })
    }

    fn can_leave(&mut self, cx: &mut Context<Self>) -> bool {
        if self.inline.is_some() {
            self.notice = "Finish or cancel the inline edit first.".into();
            cx.notify();
            return false;
        }
        if self
            .large
            .as_ref()
            .is_some_and(|editor| editor.read(cx).busy(cx))
        {
            self.notice = "Finish loading, save or discard the large file window first.".into();
            cx.notify();
            return false;
        }
        if !self.dirty(cx) {
            return true;
        }
        self.notice = "Save or revert the document first.".into();
        cx.notify();
        false
    }

    fn draft_answer(&mut self, event: &memory::AnswerDraft, cx: &mut Context<Self>) {
        if self.memory.read(cx).busy(cx) {
            self.notice = locale::tr("Finish the open handoff draft first").into();
            cx.notify();
            return;
        }
        let note = match kitweft_core::memory::answer_draft(&self.root, &event.source, &event.text)
        {
            Ok(note) => note,
            Err(e) => {
                self.notice = e.to_string();
                cx.notify();
                return;
            }
        };
        self.show_tool(Pane::Memory, cx);
        if self.pane == Pane::Memory && !self.show_agent {
            self.memory.update(cx, |p, cx| p.prepare_answer(note, cx));
            self.notice.clear();
        }
        cx.notify();
    }
    fn toggle_agent(&mut self, cx: &mut Context<Self>) {
        self.show_agent = !self.show_agent;
        if self.show_agent {
            if self.pane == Pane::Shared {
                self.shared.update(cx, |panel, cx| panel.pause(cx));
            }
            self.show_services = false;
            self.active_shell = None;
            self.sync_shell_split(cx);
            if self
                .agent
                .as_ref()
                .is_none_or(|a| a.read(cx).disconnected() && !a.read(cx).has_draft(cx))
            {
                let agent = agent::Agent::open(&self.root, cx);
                triggers::Triggers::watch(&self.triggers, &agent, cx);
                cx.subscribe(
                    &agent,
                    |s: &mut Self, source, event: &memory::AnswerDraft, cx| {
                        if s.agent.as_ref() == Some(&source) {
                            s.draft_answer(event, cx)
                        }
                    },
                )
                .detach();
                cx.observe(&agent, |_, _, cx| cx.notify()).detach();
                self.mission
                    .update(cx, |panel, _| panel.codex = Some(agent.downgrade()));
                self.agent = Some(agent);
            }
        }
        cx.notify();
    }
    fn toggle_services(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_services = !self.show_services;
        if self.show_services {
            self.active_shell = None;
            self.sync_shell_split(cx);
            self.profiles = session::profiles(&self.root);
            w.focus(&self.service_command.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn run_private(&mut self, grant: kitweft_core::secure_service::Grant, cx: &mut Context<Self>) {
        let command = grant.command().to_owned();
        if self.resolving
            || self.shells.iter().any(|tab| {
                let s = tab.read(cx);
                s.running() && s.command.as_ref() == Some(&command)
            })
        {
            self.notice = "A service is already starting or running".into();
            cx.notify();
            return;
        }
        self.resolving = true;
        self.notice = "Resolving approved references…".into();
        cx.notify();
        let root = self.root.clone();
        let script = command.clone();
        let job = cx.background_executor().spawn(async move {
            let guard = kitweft_core::session::ServiceGuard::acquire(&root, &script)?;
            let vault = kitweft_core::vault::Vault::system(&root)?;
            grant
                .launch(&vault, &root, &script, 96, 12)
                .map(|terminal| (terminal, guard))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.resolving = false;
                match result {
                    Err(e) => s.notice = e.to_string(),
                    Ok((terminal, guard)) => {
                        let service = shell::Shell::attach_guarded(
                            terminal,
                            Some(command),
                            Some(guard),
                            (96, 12),
                            cx,
                        );
                        service.update(cx, |shell, _| shell.review_pane = Some(Pane::Vault));
                        s.watch_session(&service, cx);
                        s.active_shell = Some(s.shells.len());
                        s.shells.push(service);
                        s.sync_shell_split(cx);
                        s.show_services = false;
                        s.notice = "Protected service · command output disabled".into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_unbound_command(&mut self, command: String, w: &mut Window, cx: &mut Context<Self>) {
        let field = self.service_command.read(cx);
        if self.resolving
            || !can_prepare(
                field.value(),
                &command,
                self.launch_review.is_some(),
                field.is_composing(),
            )
        {
            self.notice = "Clear the current service draft first.".into();
        } else {
            self.launch_review = None;
            self.service_command.update(cx, |i, cx| i.set(command, cx));
            w.focus(&self.service_command.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn start_service(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.resolving {
            self.notice = "Wait for the secret store operation to finish.".into();
            cx.notify();
            return;
        }
        let input = self.service_command.read(cx);
        let command = input.value().trim().to_owned();
        if input.is_composing() || command.is_empty() || input.value().chars().any(char::is_control)
        {
            self.notice = "Enter one foreground command, without line breaks.".into();
        } else if self.shells.iter().any(|tab| {
            let session = tab.read(cx);
            session.running() && session.command.as_ref() == Some(&command)
        }) {
            self.notice = "This command is already running in this workspace.".into();
        } else if let Some(profile) = self.launch_review.clone() {
            if command != profile.command().trim() {
                self.notice =
                    "Command changed. Clear the prepared command and review again.".into();
                cx.notify();
                return;
            }
            self.resolving = true;
            self.notice = "Rechecking command and workspace…".into();
            let review_pane = match &profile {
                LaunchReview::Profile(_) => Pane::Profiles,
                LaunchReview::Dependency(_) | LaunchReview::Manager(_) => Pane::Environment,
            };
            let root = self.root.clone();
            let script = command.clone();
            let job = cx.background_executor().spawn(async move {
                let guard = kitweft_core::session::ServiceGuard::acquire(&root, &script)?;
                profile.confirm(&root, &script)?;
                let cwd = match &profile {
                    LaunchReview::Manager(plan) => plan.working_directory(),
                    _ => &root,
                };
                let terminal = kitweft_core::terminal::Terminal::service(cwd, 96, 12, &script)?;
                Ok::<_, std::io::Error>((terminal, guard))
            });
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |s, cx| {
                    s.resolving = false;
                    if matches!(s.launch_review, Some(LaunchReview::Manager(_))) {
                        if s.service_command.read(cx).value() == command
                            && !s.service_command.read(cx).is_composing()
                        {
                            s.service_command
                                .update(cx, |i, cx| i.set(String::new(), cx));
                        }
                        s.launch_review = None;
                    }
                    match result {
                        Ok((terminal, guard)) => {
                            let tab = shell::Shell::attach_guarded(
                                terminal,
                                Some(command),
                                Some(guard),
                                (96, 12),
                                cx,
                            );
                            tab.update(cx, |shell, _| shell.review_pane = Some(review_pane));
                            s.watch_session(&tab, cx);
                            s.shells.push(tab);
                            if matches!(s.launch_review, Some(LaunchReview::Profile(_))) {
                                s.launch_review = None;
                            }
                            s.notice =
                                "Service started. Check its log and port for readiness.".into();
                        }
                        Err(e) => s.notice = e.to_string(),
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            match kitweft_core::session::ServiceGuard::acquire(&self.root, &command).and_then(
                |guard| shell::Shell::launch_guarded(&self.root, Some(command), Some(guard), w, cx),
            ) {
                Ok(service) => {
                    self.active_shell = Some(self.shells.len());
                    self.watch_session(&service, cx);
                    self.shells.push(service);
                    self.sync_shell_split(cx);
                    self.show_services = false;
                    self.notice.clear();
                }
                Err(e) => self.notice = format!("Could not start service · {e}"),
            }
        }
        cx.notify();
    }

    fn service_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut sessions = div().id("service-list").max_h(px(155.)).overflow_y_scroll();
        for (index, tab) in self.shells.iter().enumerate() {
            let shell = tab.read(cx);
            let Some(command) = &shell.command else {
                continue;
            };
            let session_id = tab.entity_id();
            sessions = sessions.child(
                div()
                    .id(("service", index))
                    .h(px(38.))
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .text_color(rgb(if shell.running() { MINT } else { MUTED }))
                            .child(format!("PID {}", shell.pid)),
                    )
                    .child(div().min_w_0().flex_1().truncate().child(command.clone()))
                    .child(div().text_color(rgb(MUTED)).child(shell.summary()))
                    .child(button("Logs").on_click(cx.listener(move |s, _, _, cx| {
                        let Some(index) = s
                            .shells
                            .iter()
                            .position(|tab| tab.entity_id() == session_id)
                        else {
                            return;
                        };
                        s.active_shell = Some(index);
                        s.sync_shell_split(cx);
                        s.show_services = false;
                        cx.notify()
                    })))
                    .when(shell.running(), |d| {
                        d.child(button("Stop").on_click(cx.listener(move |s, _, _, cx| {
                            let Some(tab) =
                                s.shells.iter().find(|tab| tab.entity_id() == session_id)
                            else {
                                return;
                            };
                            tab.update(cx, |shell, cx| shell.stop(cx));
                            cx.notify();
                        })))
                    })
                    .when(!shell.running(), |d| {
                        d.child(
                            button(if shell.review_pane.is_some() {
                                "Review again"
                            } else {
                                "Reuse"
                            })
                            .on_click(cx.listener(
                                move |s, _, w, cx| {
                                    let Some(tab) =
                                        s.shells.iter().find(|t| t.entity_id() == session_id)
                                    else {
                                        return;
                                    };
                                    let previous = tab.read(cx);
                                    if previous.running() {
                                        return;
                                    }
                                    if let Some(pane) = previous.review_pane {
                                        s.show_services = false;
                                        s.show_tool(pane, cx);
                                    } else if let Some(command) = previous.command.clone() {
                                        s.load_unbound_command(command, w, cx);
                                    }
                                },
                            )),
                        )
                    }),
            );
        }
        div()
            .id("services-pane")
            .flex_none()
            .flex()
            .flex_col()
            .text_sm()
            .gap_2()
            .border_t_1()
            .border_color(rgb(EDGE))
            .bg(rgb(0x171e26))
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_color(rgb(MINT)).child(locale::tr("SERVICES")))
                    .child(
                        button("Hide")
                            .on_click(cx.listener(|s, _, w, cx| s.toggle_services(w, cx))),
                    ),
            )
            .child(sessions)
            .when_some(self.launch_review.as_ref(), |d, review| {
                let info = match review {
                    LaunchReview::Profile(p) => format!(
                        "{} · {}",
                        p.name,
                        p.required_free_tcp_port.map_or_else(
                            || "No port requirement".into(),
                            |port| format!("Requires free port {port}")
                        )
                    ),
                    LaunchReview::Dependency(p) => format!(
                        "{} · {} · dependency files rechecked at launch",
                        p.command.ecosystem, p.command.label
                    ),
                    LaunchReview::Manager(p) => locale::tr(p.scope()).into(),
                };
                d.child(
                    div().flex().gap_2().child(info).child(
                        button(if matches!(review, LaunchReview::Profile(_)) {
                            "Detach profile"
                        } else {
                            "Clear reviewed command"
                        })
                        .on_click(cx.listener(|s, _, _, cx| {
                            if !s.resolving && !s.service_command.read(cx).is_composing() {
                                if let Some(
                                    review @ (LaunchReview::Dependency(_)
                                    | LaunchReview::Manager(_)),
                                ) = &s.launch_review
                                    && s.service_command.read(cx).value() == review.command()
                                {
                                    s.service_command
                                        .update(cx, |i, cx| i.set(String::new(), cx));
                                }
                                s.launch_review = None;
                                cx.notify();
                            }
                        })),
                    ),
                )
            })
            .when(!self.profiles.is_empty(), |d| {
                d.child(
                    div()
                        .id("profiles")
                        .flex()
                        .items_center()
                        .gap_2()
                        .overflow_x_scroll()
                        .child(locale::tr("Load profile"))
                        .children(self.profiles.iter().copied().map(|cmd| {
                            button(cmd).on_click(cx.listener(move |s, _, w, cx| {
                                s.load_unbound_command(cmd.into(), w, cx);
                            }))
                        })),
                )
            })
            .child(div().text_color(rgb(MUTED)).child(locale::tr(
                "Run a foreground command in the workspace root. Only start commands you trust.",
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .h(px(28.))
                            .bg(rgb(0x10151c))
                            .child(self.service_command.clone()),
                    )
                    .child(
                        button("Run service")
                            .on_click(cx.listener(|s, _, w, cx| s.start_service(w, cx))),
                    ),
            )
    }
    fn watch_session(&self, session: &Entity<shell::Shell>, cx: &mut Context<Self>) {
        triggers::Triggers::watch(&self.triggers, session, cx);
        use kitweft_core::transcript::Diagnostic;
        cx.subscribe(session, |s, tab, kind: &Diagnostic, cx| {
            if !s
                .shells
                .iter()
                .any(|item| item.entity_id() == tab.entity_id())
            {
                return;
            }
            let pane = match kind {
                Diagnostic::Permission => Pane::Permissions,
                Diagnostic::PortConflict => Pane::Monitor,
                Diagnostic::MissingCommand => Pane::Environment,
                Diagnostic::MissingPath => Pane::Files,
            };
            s.show_tool(pane, cx);
        })
        .detach();
        cx.subscribe(session, |s, tab, e: &shell::PrepareAnalysis, cx| {
            if !s
                .shells
                .iter()
                .any(|item| item.entity_id() == tab.entity_id())
            {
                return;
            }
            match s.providers.update(cx, |panel, cx| {
                panel.prepare_analysis(&e.source, &e.excerpt, cx)
            }) {
                Ok(()) => {
                    s.show_tool(Pane::Providers, cx);
                    s.notice =
                        "Editable log draft prepared in AI providers. Nothing was sent.".into();
                }
                Err(e) => s.notice = e,
            }
            cx.notify();
        })
        .detach();
        let mut state = session.read(cx).summary();
        cx.observe(session, move |_, tab, cx| {
            let next = tab.read(cx).summary();
            if state != next {
                state = next;
                cx.notify();
            }
        })
        .detach();
    }

    fn open_remote(&mut self, review: kitweft_core::ssh::Review, cx: &mut Context<Self>) {
        if self.resolving || self.pane != Pane::Shared {
            self.notice = "Return to Shared files and review the connection again.".into();
            cx.notify();
            return;
        }
        let label = review.label();
        if let Some(index) = self.shells.iter().position(|tab| {
            let shell = tab.read(cx);
            shell.running() && shell.remote.as_ref() == Some(&label)
        }) {
            self.active_shell = Some(index);
            self.show_agent = false;
            self.show_services = false;
            self.sync_shell_split(cx);
            self.notice = "Selected the existing SSH terminal.".into();
            cx.notify();
            return;
        }
        self.resolving = true;
        self.notice = format!("Starting {label}");
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { review.open(&root, 96, 18) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.resolving = false;
                match result {
                    Ok(terminal) => {
                        let tab = shell::Shell::attach_guarded(terminal, None, None, (96, 18), cx);
                        tab.update(cx, |shell, _| shell.remote = Some(label));
                        s.watch_session(&tab, cx);
                        s.active_shell = Some(s.shells.len());
                        s.shells.push(tab);
                        s.show_agent = false;
                        s.show_services = false;
                        s.sync_shell_split(cx);
                        s.notice =
                            "SSH client started. Check the terminal for connection status.".into();
                    }
                    Err(error) => s.notice = format!("SSH unavailable · {error}"),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_shell(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let result = shell::Shell::open(&self.root, w, cx);
        self.add_shell(result, cx);
    }
    #[cfg(unix)]
    fn persistent_shell(&mut self, reattach: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self
            .shells
            .iter()
            .find(|tab| tab.read(cx).persistent && tab.read(cx).running())
        {
            self.resume_shell(tab.entity_id(), cx);
            return;
        }
        let result = shell::Shell::persistent(&self.root, reattach, w, cx);
        self.add_shell(result, cx);
    }
    fn add_shell(&mut self, result: std::io::Result<Entity<shell::Shell>>, cx: &mut Context<Self>) {
        match result {
            Ok(shell) => {
                self.active_shell = Some(self.shells.len());
                self.show_services = false;
                self.watch_session(&shell, cx);
                self.shells.push(shell);
                self.sync_shell_split(cx);
                self.notice.clear();
            }
            Err(e) => self.notice = format!("Could not start shell · {e}"),
        }
        cx.notify();
    }

    fn close_shell(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.active_shell {
            let tab = self.shells[index].clone();
            let shell = tab.read(cx);
            if shell.command.is_some() && shell.running() {
                self.notice = "Stop this service before closing its log tab.".into();
                cx.notify();
                return;
            }
            self.shells.remove(index);
            if self.split_shell == Some(tab.entity_id()) {
                self.split_shell = None;
            }
            self.broadcast_selected.retain(|id| *id != tab.entity_id());
            self.broadcast_preview = None;
            self.active_shell = self.shells.len().checked_sub(1);
            self.sync_shell_split(cx);
            cx.notify();
        }
    }

    fn sync_shell_split(&mut self, cx: &mut Context<Self>) {
        // The original source can remain visible in a split after a different tab is selected.
        self.broadcast_preview = None;
        let ids = self
            .shells
            .iter()
            .map(Entity::entity_id)
            .collect::<Vec<_>>();
        let secondary = shell::split_secondary(self.active_shell, self.split_shell.as_ref(), &ids);
        let pair = self
            .active_shell
            .zip(secondary)
            .map(|(a, b)| (ids[a], ids[b]));
        if pair.is_none() {
            self.split_shell = None;
        }
        for tab in &self.shells {
            let id = tab.entity_id();
            tab.update(cx, |shell, cx| {
                shell.set_split(pair.is_some_and(|(a, b)| id == a || id == b), cx)
            });
        }
    }

    fn preview_broadcast(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.broadcast_preview = None;
        let Some(index) = self.active_shell else {
            return;
        };
        let focused = self.shells.iter().find(|tab| {
            tab.read(cx).input.focus_handle(cx).is_focused(window)
                && (tab.entity_id() == self.shells[index].entity_id()
                    || Some(tab.entity_id()) == self.split_shell)
        });
        let secondary = self
            .shells
            .iter()
            .find(|tab| Some(tab.entity_id()) == self.split_shell);
        let source = if let Some(source) = focused {
            source
        } else if let Some(other) = secondary {
            let first = self.shells[index].read(cx).input.read(cx).value();
            let second = other.read(cx).input.read(cx).value();
            match shell::choose_split_source(first, second) {
                Ok(true) => other,
                Ok(false) => &self.shells[index],
                Err(()) => {
                    self.notice = "Select the command field to broadcast from.".into();
                    cx.notify();
                    return;
                }
            }
        } else {
            &self.shells[index]
        };
        if !source.read(cx).can_broadcast() {
            self.broadcast_preview = None;
            self.notice = "Only a running local shell can supply a broadcast.".into();
            cx.notify();
            return;
        }
        let field = source.read(cx).input.clone();
        if field.read(cx).is_composing() {
            self.notice = "Finish text composition before broadcasting.".into();
            cx.notify();
            return;
        }
        let line = field.read(cx).value().to_owned();
        let live = self
            .shells
            .iter()
            .filter(|tab| tab.read(cx).can_broadcast())
            .map(Entity::entity_id)
            .collect::<Vec<_>>();
        shell::retain_live_selection(&mut self.broadcast_selected, &live);
        let targets = self
            .shells
            .iter()
            .filter_map(|tab| {
                let shell = tab.read(cx);
                (self.broadcast_selected.contains(&tab.entity_id()) && shell.can_broadcast())
                    .then_some(tab.entity_id())
            })
            .collect::<Vec<_>>();
        if targets.is_empty()
            || line.trim().is_empty()
            || line.len() > 1023
            || line.chars().any(char::is_control)
        {
            self.notice =
                "Select running shells and enter one nonempty line of at most 1023 bytes.".into();
        } else {
            self.broadcast_preview = Some((line, targets, source.entity_id()));
            self.notice.clear();
        }
        cx.notify();
    }

    fn confirm_broadcast(&mut self, cx: &mut Context<Self>) {
        let Some((line, targets, source)) = self.broadcast_preview.take() else {
            return;
        };
        let current = self
            .shells
            .iter()
            .find(|tab| tab.entity_id() == source)
            .map(|tab| tab.read(cx).input.clone());
        if self.active_shell.is_none_or(|index| {
            self.shells[index].entity_id() != source && self.split_shell != Some(source)
        }) || current
            .as_ref()
            .is_none_or(|field| field.read(cx).is_composing() || field.read(cx).value() != line)
            || targets.len() != self.broadcast_selected.len()
            || targets
                .iter()
                .any(|id| !self.broadcast_selected.contains(id))
            || targets.iter().any(|id| {
                !self.shells.iter().any(|tab| {
                    let shell = tab.read(cx);
                    tab.entity_id() == *id && shell.can_broadcast()
                })
            })
        {
            self.notice = "Shell selection or command changed. Preview again.".into();
            cx.notify();
            return;
        }
        let mut sent = 0;
        for id in targets {
            let Some(tab) = self.shells.iter().find(|tab| tab.entity_id() == id) else {
                break;
            };
            match tab.update(cx, |shell, cx| shell.send_broadcast(&line, cx)) {
                Ok(()) => sent += 1,
                Err(error) => {
                    self.notice = format!("Sent to {sent} shells; selected shell failed · {error}");
                    cx.notify();
                    return;
                }
            }
        }
        if let Some(field) = current {
            field.update(cx, |input, cx| input.set(String::new(), cx));
        }
        self.notice = format!("Sent to {sent} shells");
        cx.notify();
    }

    fn terminal_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let index = self.active_shell.unwrap();
        let ids = self
            .shells
            .iter()
            .map(Entity::entity_id)
            .collect::<Vec<_>>();
        let secondary = shell::split_secondary(self.active_shell, self.split_shell.as_ref(), &ids);
        let mut tabs = div()
            .id("shell-tabs")
            .overflow_x_scroll()
            .flex()
            .flex_1()
            .gap_2()
            .items_center();
        for (i, tab) in self.shells.iter().enumerate() {
            let shell = tab.read(cx);
            let title = format!(
                "{}  {}  {}",
                if shell.running() { "●" } else { "○" },
                if shell.persistent {
                    "tmux"
                } else if shell.remote.is_some() {
                    "SSH"
                } else if shell.command.is_some() {
                    "service"
                } else {
                    shell.shell_name
                },
                shell.pid
            );
            tabs = tabs.child(
                div()
                    .id(("shell", i))
                    .flex_none()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(rgb(if i == index { MINT } else { MUTED }))
                    .when(i == index, |d| d.bg(rgb(0x203933)))
                    .child(title)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.active_shell = Some(i);
                        s.sync_shell_split(cx);
                        w.focus(&s.shells[i].read(cx).input.focus_handle(cx), cx);
                        cx.notify();
                    })),
            );
            if i != index {
                let id = tab.entity_id();
                tabs = tabs.child(
                    button(if self.split_shell == Some(id) {
                        "✓ Split"
                    } else {
                        "Split"
                    })
                    .id(("split", i))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.split_shell = if s.split_shell == Some(id) {
                            None
                        } else {
                            Some(id)
                        };
                        s.sync_shell_split(cx);
                        cx.notify();
                    })),
                );
            }
            if shell.can_broadcast() {
                let id = tab.entity_id();
                let selected = self.broadcast_selected.contains(&id);
                tabs = tabs.child(
                    button(if selected { "✓ Send" } else { "+ Send" })
                        .id(("send-target", i))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if selected {
                                s.broadcast_selected.retain(|item| *item != id);
                            } else {
                                s.broadcast_selected.push(id);
                            }
                            s.broadcast_preview = None;
                            cx.notify();
                        })),
                );
            }
        }
        div()
            .id("terminal-pane")
            .flex_none()
            .border_t_1()
            .border_color(rgb(EDGE))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .px_4()
                    .py_1()
                    .bg(rgb(0x171e26))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(locale::tr("TERMINAL")),
                    )
                    .child(tabs)
                    .child(
                        button("+ Shell").on_click(cx.listener(|s, _, w, cx| s.open_shell(w, cx))),
                    )
                    .child(
                        button("Close tab").on_click(cx.listener(|s, _, _, cx| s.close_shell(cx))),
                    )
                    .child(
                        button("Broadcast preview")
                            .on_click(cx.listener(|s, _, w, cx| s.preview_broadcast(w, cx))),
                    )
                    .child(button("Hide").on_click(cx.listener(|s, _, _, cx| {
                        s.active_shell = None;
                        s.sync_shell_split(cx);
                        cx.notify()
                    }))),
            )
            .when_some(
                self.broadcast_preview.as_ref(),
                |panel, (line, targets, _)| {
                    panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .py_1()
                            .child(format!("Send to {} shells: {}", targets.len(), line))
                            .child(
                                button("Confirm send")
                                    .on_click(cx.listener(|s, _, _, cx| s.confirm_broadcast(cx))),
                            )
                            .child(button("Cancel").on_click(cx.listener(|s, _, _, cx| {
                                s.broadcast_preview = None;
                                cx.notify();
                            }))),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .w_full()
                    .child(div().flex_1().min_w_0().child(self.shells[index].clone()))
                    .when_some(
                        secondary.map(|index| self.shells[index].clone()),
                        |row, secondary| {
                            row.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .border_l_1()
                                    .border_color(rgb(EDGE))
                                    .child(secondary.clone()),
                            )
                        },
                    ),
            )
    }

    fn can_switch(&mut self, cx: &mut Context<Self>) -> bool {
        if self.projects.read(cx).editing() {
            self.notice = "Save or cancel the project field first.".into();
            cx.notify();
            return false;
        }
        let blocker = if self.extensions.read(cx).reviewing() {
            Some(locale::tr(
                "Finish or cancel the review in Extensions before leaving.",
            ))
        } else if self.semantic.busy {
            Some("Wait for the local model to finish.")
        } else if self.appearance.read(cx).dirty(cx) {
            Some("Apply or discard the theme draft first.")
        } else if self.service_chains.read(cx).busy() {
            Some("Wait for the service chain to finish.")
        } else if self.release_assets.read(cx).busy() {
            Some("Wait for the release download to finish.")
        } else if self.ide_bridge.read(cx).busy() {
            Some("Wait for the IDE exchange to finish.")
        } else if self.service_profiles.read(cx).busy(cx) {
            Some("Save or clear the service profile draft first.")
        } else if self.inventory.read(cx).busy() {
            Some("Wait for harness inventory to finish.")
        } else if self.worktrees.read(cx).has_service() {
            Some("Stop the worktree service or refresh its exit status first.")
        } else if self.updates.read(cx).busy() {
            Some("Wait for package verification to finish.")
        } else if self.memory.read(cx).busy(cx) {
            Some("Save or clear the AI handoff draft first.")
        } else if self.triggers.read(cx).busy() {
            Some("Pause armed triggers and wait for running workflows to finish.")
        } else if self.debugger.read(cx).busy() {
            Some("Stop the active debug session first.")
        } else if self.shared.read(cx).busy(cx) {
            Some("Finish the shared operation or resolve unsent changes in Shared files.")
        } else if self.resolving || self.vault.read(cx).busy() {
            Some("Wait for the secret store operation to finish.")
        } else {
            None
        };
        if let Some(message) = blocker {
            self.notice = message.into();
            cx.notify();
            return false;
        }
        if self.finding || self.buffers.iter().any(|b| b.dirty(cx)) {
            self.notice = "Finish searching and save all unsaved tabs first.".into();
            cx.notify();
            return false;
        }
        if self.integrate.read(cx).busy()
            || self.git_ops.read(cx).busy()
            || self.monitor.read(cx).busy()
            || self.extensions.read(cx).busy()
            || self.mission.read(cx).busy()
            || self.harness_busy
            || self.checking
            || self.environment.read(cx).busy()
            || self.workflow.read(cx).busy()
            || self.backups.read(cx).busy()
        {
            self.notice = "Wait for workspace checks to finish.".into();
            cx.notify();
            return false;
        }
        if self.mission.read(cx).has_draft(cx)
            || self.providers.read(cx).busy()
            || self.providers.read(cx).has_draft(cx)
        {
            self.notice = locale::tr("Finish your AI request or clear its draft first.").into();
            cx.notify();
            return false;
        }
        if self.integrate.read(cx).busy()
            || self.git_ops.read(cx).busy()
            || self.git_busy
            || self.source.read(cx).busy
            || self.remotes.read(cx).busy()
            || self.worktrees.read(cx).busy()
            || self.history.read(cx).busy()
        {
            self.notice = "A Git operation is in progress.".into();
            cx.notify();
            return false;
        }
        if !self.can_leave(cx) {
            return false;
        }
        if self.agent.as_ref().is_some_and(|a| a.read(cx).busy()) {
            self.notice = "Wait for Codex or interrupt its running turn first.".into();
            cx.notify();
            return false;
        }
        if self
            .agent
            .as_ref()
            .is_some_and(|a| a.read(cx).has_draft(cx))
        {
            self.notice =
                "Save your prompt elsewhere or clear the Codex draft before leaving.".into();
            cx.notify();
            return false;
        }
        if self.shells.iter().any(|tab| tab.read(cx).running()) {
            self.notice =
                "Stop services and close live shell tabs before switching workspaces or quitting."
                    .into();
            cx.notify();
            return false;
        }
        true
    }
    fn pick(&mut self, cx: &mut Context<Self>) {
        if !self.can_switch(cx) {
            return;
        }
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open workspace".into()),
        });
        cx.spawn(async move |this, cx| {
            let answer = choice.await;
            let _ = this.update(cx, |s, cx| {
                match answer {
                    Ok(Ok(Some(paths))) if !paths.is_empty() && s.can_switch(cx) => {
                        match paths[0].canonicalize() {
                            Ok(path) => s.change_root(path, cx),
                            Err(e) => s.notice = e.to_string(),
                        }
                    }
                    Ok(Err(e)) => s.notice = e.to_string(),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_file(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if path.is_symlink() {
            self.notice = "Symbolic links are not editable".into();
            cx.notify();
            return;
        }
        if path.is_dir() {
            self.browse(path, cx);
            cx.notify();
            return;
        }
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 2 * 1024 * 1024)
            && !self.buffers.iter().any(|b| b.document.path() == path)
            && !self.document.as_ref().is_some_and(|d| d.path() == path)
        {
            if self.pane == Pane::Large {
                if !self.can_leave(cx) {
                    return;
                }
            } else {
                self.show_tool(Pane::Large, cx);
            }
            if self.pane == Pane::Large {
                let root = self.root.clone();
                self.large = Some(cx.new(|cx| large_file::LargeFile::new(root, path, cx)));
                self.request += 1;
                self.notice = "Large file · use Files to return to the workspace".into();
                cx.notify();
            }
            return;
        }
        self.activate_file(path, w, cx)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = &mut self.document else {
            return;
        };
        let input = self.input.read(cx);
        if input.is_composing() {
            self.notice = "Finish composing before saving.".into();
        } else if input.value() != doc.text() {
            self.notice = match doc.save(input.value()) {
                Ok(()) => "Saved".into(),
                Err(e) => format!("Save blocked: {e}"),
            };
        }
        cx.notify();
    }

    fn inspect(&mut self, cx: &mut Context<Self>) {
        self.git_action(None, cx);
    }

    fn git_action(&mut self, target: Option<git::Change>, cx: &mut Context<Self>) {
        if self.git_busy || !self.can_leave(cx) {
            return;
        }
        if let Some(change) = target.as_ref()
            && !self.changes.contains(change)
        {
            return;
        }
        self.request += 1;
        self.git_busy = true;
        let request = self.request;
        let root = self.root.clone();
        self.notice = if target.is_some() {
            "Updating Git index…"
        } else {
            "Reading Git status…"
        }
        .into();
        cx.notify();
        let summary_only = self.pane == Pane::Overview && target.is_none();
        if summary_only {
            self.git_summary = None;
            self.changes.clear();
            self.lines.clear();
            if self.document.is_none() {
                self.title = "Workspace overview".into();
            }
        }
        let job = cx.background_executor().spawn(async move {
            let action = target.map(|change| git::set_staged(&root, &change, !change.staged));
            let snapshot = (|| -> Result<_, String> {
                let (branch, changes) = git::snapshot(&root)?;
                let diff = if summary_only {
                    None
                } else {
                    Some(git::diff(&root)?)
                };
                Ok((changes, branch, diff))
            })();
            (action, snapshot)
        });
        cx.spawn(async move |this, cx| {
            let (action, snapshot) = job.await;
            let _ = this.update(cx, |s, cx| {
                s.git_busy = false;
                cx.notify();
                if request != s.request || !s.can_leave(cx) {
                    return;
                }
                match snapshot {
                    Ok((changes, branch, diff)) => {
                        s.git_summary = Some(home::GitOverview::new(branch.clone(), &changes));
                        let Some(diff) = diff else {
                            s.notice = locale::tr("Local Git snapshot").into();
                            return;
                        };
                        let report = format!("{branch}\n{diff}");
                        s.title = "Git  /  Status & changes".into();
                        s.lines = report.lines().map(String::from).collect();
                        s.changes = changes;
                        s.document = None;
                        s.notice = match action {
                            Some(Err(e)) => e,
                            Some(Ok(())) => "Git index updated · Working files preserved".into(),
                            None => {
                                "Git snapshot · Stage and unstage affect the entire selected file"
                                    .into()
                            }
                        };
                    }
                    Err(e) => {
                        s.git_summary = None;
                        if summary_only {
                            s.notice = e;
                            return;
                        }
                        s.changes.clear();
                        s.lines.clear();
                        if s.document.is_none() {
                            s.overview()
                        }
                        s.notice = match action {
                            Some(Ok(())) => format!("Index updated, refresh failed: {e}"),
                            Some(Err(reason)) => format!("{reason} · Refresh failed: {e}"),
                            None => e,
                        };
                    }
                }
            });
        })
        .detach();
    }

    fn git_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let height = (self.changes.len().min(5) * 34) as f32;
        let staged = self.changes.iter().filter(|item| item.staged).count();
        let title = if self.changes.is_empty() {
            "Working tree clean".into()
        } else {
            format!("{} changed   ·   {staged} staged", self.changes.len())
        };
        div()
            .flex_none()
            .border_b_1()
            .border_color(rgb(EDGE))
            .pb_2()
            .child(
                div()
                    .px_5()
                    .pb_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_sm()
                    .child(title)
                    .child(button("Refresh").on_click(cx.listener(|s, _, _, cx| s.inspect(cx)))),
            )
            .when(!self.changes.is_empty(), |d| {
                d.child(
                    uniform_list(
                        ("git-files", self.request as usize),
                        self.changes.len(),
                        cx.processor(|s, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|i| {
                                    let item = &s.changes[i];
                                    let mixed = item.staged && item.unstaged
                                        || s.changes.iter().filter(|c| c.path == item.path).count()
                                            != 1;
                                    let name =
                                        item.path.to_string_lossy().escape_debug().to_string();
                                    div()
                                        .id(("change", i))
                                        .h(px(34.))
                                        .flex()
                                        .items_center()
                                        .px_5()
                                        .gap_3()
                                        .text_sm()
                                        .child(
                                            div()
                                                .w(px(90.))
                                                .text_color(rgb(if item.staged {
                                                    MINT
                                                } else {
                                                    MUTED
                                                }))
                                                .child(if mixed {
                                                    locale::tr("Mixed")
                                                } else if item.staged {
                                                    locale::tr("Staged")
                                                } else {
                                                    locale::tr("Unstaged")
                                                }),
                                        )
                                        .child(div().flex_1().min_w_0().truncate().child(name))
                                        .when(!s.git_busy && item.unstaged, |d| {
                                            let path = item.path.clone();
                                            d.child(button("Hunks").on_click(cx.listener(
                                                move |s, _, _, cx| {
                                                    s.select_hunks(path.clone(), false, cx)
                                                },
                                            )))
                                        })
                                        .when(!s.git_busy && item.staged, |d| {
                                            let path = item.path.clone();
                                            d.child(button("Staged hunks").on_click(cx.listener(
                                                move |s, _, _, cx| {
                                                    s.select_hunks(path.clone(), true, cx)
                                                },
                                            )))
                                        })
                                        .when(mixed, |d| {
                                            d.child(
                                                div()
                                                    .text_color(rgb(MUTED))
                                                    .child(locale::tr("Review required")),
                                            )
                                        })
                                        .when(!mixed && !s.git_busy, |d| {
                                            let change = item.clone();
                                            d.child(
                                                button(if item.staged {
                                                    "Unstage"
                                                } else {
                                                    "Stage"
                                                })
                                                .on_click(cx.listener(move |s, _, _, cx| {
                                                    s.git_action(Some(change.clone()), cx)
                                                })),
                                            )
                                        })
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .h(px(height)),
                )
            })
    }
}

fn register_navigation(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-k"
            } else {
                "ctrl-k"
            },
            palette::Commands,
            None,
        ),
        KeyBinding::new("down", palette::NextResult, Some("ToolSearch")),
        KeyBinding::new("up", palette::PreviousResult, Some("ToolSearch")),
        KeyBinding::new("enter", palette::ChooseTool, Some("ToolSearch")),
        KeyBinding::new("escape", palette::DismissTools, Some("ToolSearch")),
    ]);

    cx.bind_keys([
        KeyBinding::new("tab", Next, None),
        KeyBinding::new("shift-tab", Previous, None),
    ]);
}

fn keyboard_focus(style: StyleRefinement) -> StyleRefinement {
    style
        .bg(rgb(0x26455a))
        .text_color(rgb(0xffffff))
        .underline()
}

fn button(name: &'static str) -> Stateful<Div> {
    let theme = appearance::current();
    div()
        .id(name)
        .role(Role::Button)
        .aria_label(locale::tr(name))
        .tab_index(0)
        .focus_visible(keyboard_focus)
        .cursor_pointer()
        .rounded_md()
        .text_sm()
        .px(px(if theme.compact { 7. } else { 12. }))
        .py_1()
        .bg(rgb(0x283440))
        .text_color(rgb(0xe3edf4))
        .hover(move |s| {
            s.bg(rgb(0x354756))
                .text_color(rgb(appearance::accent(theme)))
        })
        .when_some(provider_icon::icon(name), |d, icon| {
            d.flex().items_center().gap_1().child(icon)
        })
        .child(locale::tr(name))
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.document.is_some();
        let simple_home = self.simple_home();
        let root = self.root.clone();
        let mut sidebar = div()
            .w(px(if self.explorer == Explorer::Narrow {
                185.
            } else {
                255.
            }))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(0x171e26))
            .border_r_1()
            .border_color(rgb(EDGE))
            .child(
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_color(rgb(MINT)).child(label(&root)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(self.stack_label.clone()),
                    ),
            )
            .when(
                self.pane == Pane::Files
                    && (!self.shells.is_empty() || self.mission.read(cx).activity().is_some()),
                |d| d.child(self.work_sidebar(cx)),
            )
            .when(
                simple_home && self.recent.as_ref().is_some_and(|paths| !paths.is_empty()),
                |d| {
                    d.child(
                        div()
                            .id("project-shortcuts")
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .px_4()
                            .pb_3()
                            .child(self.project_shortcuts(cx)),
                    )
                },
            )
            .child(
                div()
                    .px_4()
                    .pb_2()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(locale::tr(if self.folder_scan.is_some() {
                        "Reading folder…"
                    } else {
                        "EXPLORER"
                    })),
            );
        if self.folder != root {
            sidebar = sidebar.child(button("↑  Parent folder").on_click(cx.listener(
                |s, _, _, cx| {
                    if let Some(parent) = s.folder.parent() {
                        s.browse(parent.to_owned(), cx);
                        cx.notify()
                    }
                },
            )));
        }
        sidebar = sidebar
            .child(
                uniform_list(
                    "files",
                    self.listing.paths.len(),
                    cx.processor(|s, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|i| {
                                let file = s.listing.paths[i].clone();
                                let dir = i < s.listing.directories;
                                let name = label(&file);
                                div()
                                    .id(("file", i))
                                    .h(px(30.))
                                    .px_4()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_sm()
                                    .role(Role::Button)
                                    .aria_label(name.clone())
                                    .tab_index(0)
                                    .focus_visible(keyboard_focus)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(0x263441)))
                                    .child(
                                        div()
                                            .w(px(14.))
                                            .text_color(rgb(if dir { MINT } else { MUTED }))
                                            .child(if dir { "▸" } else { "·" }),
                                    )
                                    .child(div().truncate().child(name))
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.open_file(file.clone(), w, cx)
                                    }))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1(),
            )
            .when(self.git_available, |d| {
                d.child(
                    div().p_3().child(
                        button("Trust & inspect Git")
                            .on_click(cx.listener(|s, _, _, cx| s.inspect(cx))),
                    ),
                )
            });
        let body = uniform_list(
            ("lines", self.request as usize),
            self.lines.len(),
            cx.processor(|s, range: std::ops::Range<usize>, _, _| {
                range
                    .map(|i| {
                        let text = &s.lines[i];

                        let color = if text.starts_with('+') {
                            MINT
                        } else if text.starts_with('-') {
                            0xff9d91
                        } else {
                            0xd3dae5
                        };
                        div()
                            .id(("row", i))
                            .h(px(26.))
                            .flex()
                            .items_center()
                            .text_sm()
                            .font_family("Menlo")
                            .text_color(rgb(color))
                            .px_5()
                            .when(i == 0, |d| {
                                d.text_color(rgb(MINT)).font_weight(FontWeight::BOLD)
                            })
                            .child(div().truncate().child(text.clone()))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1();
        let mut panel = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .when(!simple_home, |panel| {
                panel.child(
                    div()
                        .h(px(48.))
                        .px_5()
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(rgb(EDGE))
                        .text_sm()
                        .gap_3()
                        .when(editing || !self.lines.is_empty(), |d| {
                            d.child(button("Overview").on_click(cx.listener(|s, _, _, cx| {
                                if s.can_leave(cx) {
                                    s.request += 1;
                                    s.overview();
                                    s.notice.clear();
                                    cx.notify();
                                }
                            })))
                        })
                        .child(div().flex_1().truncate().child(
                            if self.title == "Workspace overview" {
                                locale::tr("Workspace overview").to_owned()
                            } else {
                                self.title.clone()
                            },
                        ))
                        .child(button("Editor tools").on_click(cx.listener(|s, _, _, cx| {
                            s.editor_tools_open = !s.editor_tools_open;
                            cx.notify();
                        })))
                        .when(editing, |d| {
                            d.child(
                                button("Find")
                                    .on_click(cx.listener(|s, _, w, cx| s.toggle_search(w, cx))),
                            )
                        })
                        .when(editing, |d| {
                            d.child(
                                button("AI edit")
                                    .on_click(cx.listener(|s, _, w, cx| s.open_inline(w, cx))),
                            )
                            .child(
                                button("Close file")
                                    .on_click(cx.listener(|s, _, w, cx| s.close_active(w, cx))),
                            )
                        })
                        .when(editing && self.title.ends_with(".rs"), |d| {
                            d.child(
                                button("Trust & diagnose Rust")
                                    .on_click(cx.listener(|s, _, _, cx| s.diagnose(cx))),
                            )
                        })
                        .when(self.dirty(cx), |d| {
                            d.child(div().text_color(rgb(MINT)).child(locale::tr("● Unsaved")))
                        }),
                )
            })
            .when(self.editor_tools_open, |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .px_4()
                        .py_2()
                        .child(
                            button("Remember tabs")
                                .on_click(cx.listener(|s, _, _, cx| s.remember_tabs(cx))),
                        )
                        .child(
                            button("Restore tabs")
                                .on_click(cx.listener(|s, _, w, cx| s.restore_tabs(w, cx))),
                        )
                        .when(editing, |d| {
                            d.child(
                                button("Prepare IDE selection").on_click(
                                    cx.listener(|s, _, _, cx| s.prepare_ide_selection(cx)),
                                ),
                            )
                            .child(
                                button("Trust & run Tree-sitter").on_click(
                                    cx.listener(|s, _, _, cx| s.tree_sitter_highlight(cx)),
                                ),
                            )
                        }),
                )
            })
            .child(div().h(px(12.)))
            .when(!self.lines.is_empty(), |panel| {
                panel.child(self.git_files(cx))
            })
            .when(!self.buffers.is_empty(), |d| d.child(self.editor_tabs(cx)))
            .when(self.inline.is_some(), |d| d.child(self.inline_panel(cx)))
            .when(self.searching, |d| {
                d.child(self.search_bar(cx))
                    .when(self.rename.is_some(), |d| d.child(self.rename_preview(cx)))
                    .when(!self.completions.is_empty(), |d| {
                        d.child(self.completion_choices(cx))
                    })
                    .when(!self.matches.is_empty(), |d| {
                        d.child(self.search_results(cx))
                    })
            })
            .child(if editing {
                self.editor_area(cx).into_any_element()
            } else if self.lines.is_empty() {
                self.welcome(cx).into_any_element()
            } else {
                body.into_any_element()
            });
        if editing {
            if !self.diagnostics.is_empty() {
                panel = panel.child(
                    div()
                        .id("diagnostics")
                        .max_h(px(120.))
                        .overflow_y_scroll()
                        .text_sm()
                        .p_2()
                        .bg(rgb(0x202935))
                        .children(
                            self.diagnostics
                                .iter()
                                .map(|(label, _)| div().child(label.clone())),
                        ),
                );
            }
            panel = panel.child(
                div()
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .bg(rgb(0x1d2832))
                    .child(div().text_xs().text_color(rgb(MINT)).child({
                        let (line, column) = self.input.read(cx).position();
                        format!("Ln {line}    Col {column}     UTF-8")
                    }))
                    .child(div().flex_1())
                    .child(button("Revert").on_click(cx.listener(|s, _, w, cx| {
                        if let Some(doc) = &s.document {
                            s.input
                                .update(cx, |input, cx| input.revert(doc.text(), w, cx));
                            w.focus(&s.input.focus_handle(cx), cx);
                            s.notice.clear();
                            cx.notify();
                        }
                    })))
                    .child(
                        button("Save")
                            .bg(rgb(MINT))
                            .text_color(rgb(0x102a23))
                            .on_click(cx.listener(|s, _, _, cx| s.save(cx))),
                    ),
            );
        }
        div()
            .id("workspace")
            .when(appearance::current().font == "mono", |d| {
                d.font_family(if cfg!(windows) {
                    "Consolas"
                } else if cfg!(target_os = "macos") {
                    "Menlo"
                } else {
                    "DejaVu Sans Mono"
                })
            })
            .when(appearance::current().font == "serif", |d| {
                d.font_family(if cfg!(target_os = "linux") {
                    "DejaVu Serif"
                } else {
                    "Times New Roman"
                })
            })
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x11161c))
            .text_color(rgb(0xe5eaf0))
            .on_action(cx.listener(|s, _: &palette::Commands, w, cx| s.toggle_palette(w, cx)))
            .on_action(cx.listener(|s, _: &palette::NextResult, _, cx| s.move_result(true, cx)))
            .on_action(
                cx.listener(|s, _: &palette::PreviousResult, _, cx| s.move_result(false, cx)),
            )
            .on_action(cx.listener(|s, _: &palette::ChooseTool, w, cx| s.choose_first(w, cx)))
            .on_action(cx.listener(|s, _: &palette::DismissTools, w, cx| s.close_palette(w, cx)))
            .on_action(cx.listener(|s, _: &Find, w, cx| s.toggle_search(w, cx)))
            .on_action(cx.listener(|s, _: &Save, w, cx| s.save_focused(w, cx)))
            .on_action(cx.listener(|s, _: &Open, _, cx| s.pick(cx)))
            .on_action(cx.listener(|_, _: &Next, w, cx| w.focus_next(cx)))
            .on_action(cx.listener(|_, _: &Previous, w, cx| w.focus_prev(cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .px_4()
                    .h(px(56.))
                    .bg(rgb(0x151c23))
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .child(appearance::brand(appearance::current()))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .id("workspace-path")
                            .role(Role::Button)
                            .aria_label(self.folder.display().to_string())
                            .tab_index(0)
                            .focus_visible(keyboard_focus)
                            .cursor_pointer()
                            .hover(|d| d.text_color(rgb(MINT)))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.full_path = !s.full_path;
                                cx.notify();
                            }))
                            .child(match self.folder.strip_prefix(&self.root) {
                                Ok(relative)
                                    if !self.full_path && relative.as_os_str().is_empty() =>
                                {
                                    label(&self.root)
                                }
                                Ok(relative) if !self.full_path => {
                                    format!("{}  /  {}", label(&self.root), relative.display())
                                }
                                _ => self.folder.display().to_string(),
                            }),
                    )
                    .when(simple_home, |d| {
                        d.child(
                            button("Projects").on_click(
                                cx.listener(|s, _, _, cx| s.show_tool(Pane::Projects, cx)),
                            ),
                        )
                        .child(
                            button("Codex").on_click(cx.listener(|s, _, _, cx| s.toggle_agent(cx))),
                        )
                        .child(
                            button("AI chat").on_click(
                                cx.listener(|s, _, _, cx| s.show_tool(Pane::Providers, cx)),
                            ),
                        )
                        .child(
                            button("All tools")
                                .on_click(cx.listener(|s, _, w, cx| s.toggle_palette(w, cx))),
                        )
                    })
                    .when(!simple_home, |d| {
                        d.child(
                            button(if self.shells.is_empty() {
                                "Start shell"
                            } else {
                                "Terminal"
                            })
                            .on_click(cx.listener(|s, _, w, cx| {
                                if s.shells.is_empty() {
                                    s.open_shell(w, cx)
                                } else {
                                    s.show_services = false;
                                    s.active_shell = Some(s.active_shell.unwrap_or(0));
                                    s.sync_shell_split(cx);
                                    cx.notify()
                                }
                            })),
                        )
                        .child(
                            button("Services")
                                .on_click(cx.listener(|s, _, w, cx| s.toggle_services(w, cx))),
                        )
                        .child(
                            button(if self.show_agent {
                                "Workspace"
                            } else {
                                "Codex"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.toggle_agent(cx);
                            })),
                        )
                    })
                    .child(button(locale::label()).on_click(cx.listener(|s, _, _, cx| {
                        match locale::cycle() {
                            Ok(()) => cx.refresh_windows(),
                            Err(e) => s.notice = e.to_string(),
                        }
                        cx.notify();
                    })))
                    .when(!simple_home, |d| {
                        d.child(
                            button("Remember").on_click(cx.listener(|s, _, _, cx| s.remember(cx))),
                        )
                    })
                    .child(button("Open folder").on_click(cx.listener(|s, _, _, cx| s.pick(cx)))),
            )
            .when(!simple_home, |d| d.child(self.toolbar(cx)))
            .when(self.palette_open, |d| d.child(self.palette(cx)))
            .child(
                if let Some(agent) = self.agent.as_ref().filter(|_| self.show_agent) {
                    div().flex_1().min_h_0().child(agent.clone())
                } else {
                    let body = div().flex_1().min_h_0();
                    match self.pane {
                        Pane::Profiles => body.child(self.service_profiles.clone()),
                        Pane::Recovery => body.child(self.return_panel(cx)),
                        Pane::Appearance => body.child(self.appearance.clone()),
                        Pane::Semantic => body.child(self.semantic_panel(cx)),
                        Pane::ServiceChains => body.child(self.service_chains.clone()),
                        Pane::ReleaseAssets => body.child(self.release_assets.clone()),
                        Pane::IdeBridge => body
                            .child(
                                button("Open reviewed IDE selection").on_click(
                                    cx.listener(|s, _, w, cx| s.open_ide_selection(w, cx)),
                                ),
                            )
                            .child(self.ide_bridge.clone()),
                        Pane::Control => body.child(self.mission.clone()),
                        Pane::Extensions => body.child(self.extensions.clone()),
                        Pane::Usage => body.child(self.usage.clone()),
                        Pane::Monitor => body.child(self.monitor.clone()),
                        Pane::GitOps => body.child(self.git_ops.clone()),
                        Pane::Integration => body.child(self.integrate.clone()),
                        Pane::Vault => body.child(self.vault.clone()),
                        Pane::Triggers => body.child(self.triggers.clone()),
                        Pane::Shared => body.child(self.shared.clone()),
                        Pane::Debugger => {
                            body.flex()
                                .flex_col()
                                .child(div().child(button("Open stopped source").on_click(
                                    cx.listener(|s, _, w, cx| s.open_debug_location(w, cx)),
                                )))
                                .child(div().flex_1().min_h_0().child(self.debugger.clone()))
                        }
                        Pane::Memory => body.child(self.memory.clone()),
                        Pane::Updates => body.child(self.updates.clone()),
                        Pane::Inventory => body.child(self.inventory.clone()),
                        Pane::Permissions => body.child(self.permissions.clone()),
                        Pane::Large => {
                            body.when_some(self.large.clone(), |d, editor| d.child(editor))
                        }
                        Pane::Files => {
                            let width = f32::from(window.bounds().size.width);
                            let dock = self
                                .dock
                                .and_then(|pane| self.docked_panel(pane, width, cx));
                            let area = if dock.is_some() && width < 1220.
                                || self.explorer == Explorer::Hidden
                            {
                                body.flex().child(panel)
                            } else if self.explorer == Explorer::Right {
                                body.flex().child(panel).child(sidebar)
                            } else {
                                body.flex().child(sidebar).child(panel)
                            };
                            area.when_some(dock, |d, p| d.child(p))
                        }
                        Pane::Overview => body.child(self.project_overview(cx)),
                        Pane::Source => body.child(self.source.clone()),
                        Pane::Projects => body.child(self.projects.clone()),
                        Pane::Remote => body.child(self.remotes.clone()),
                        Pane::Providers => body.child(self.providers.clone()),
                        Pane::Worktrees => body.child(self.worktrees.clone()),
                        Pane::Environment => body.child(self.environment.clone()),
                        Pane::Workflow => body.child(self.workflow.clone()),
                        Pane::History => body.child(self.history.clone()),
                        Pane::Backups => body.child(self.backups.clone()),
                    }
                },
            )
            .when(self.show_services, |d| d.child(self.service_panel(cx)))
            .when(self.active_shell.is_some(), |d| {
                d.child(self.terminal_panel(cx))
            })
            .child(
                div()
                    .flex()
                    .px_4()
                    .items_center()
                    .h(px(32.))
                    .text_xs()
                    .bg(rgb(0x20322f))
                    .text_color(rgb(0xb3e8d8))
                    .child(if self.notice.is_empty() {
                        locale::tr("Local workspace").to_string()
                    } else {
                        self.notice.clone()
                    }),
            )
    }
}

pub fn main() {
    match std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(|s| s.to_str())
    {
        Some("--version") => {
            println!("Kitweft {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some("--third-party-notices") => {
            print!(
                "{}\n{}",
                include_str!("../assets/providers/LICENSE"),
                include_str!("../../../docs/licenses/GPUI-APACHE-2.0")
            );
            return;
        }
        _ => {}
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--ide-send")) {
        let args = std::env::args_os().skip(2).collect::<Vec<_>>();
        if let Err(e) = kitweft_core::ide_bridge::send_position(&args) {
            eprintln!("IDE exchange failed: {e}");
            std::process::exit(2);
        }
        return;
    }
    let (entry, requested) = launcher::parse(std::env::args_os().skip(1)).unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(2)
    });
    let restored = if requested.is_none() {
        session::state_file().and_then(|file| session::restore(&file))
    } else {
        None
    };
    let (root, initial_file) = restored.unwrap_or_else(|| {
        let path = requested
            .unwrap_or_else(|| PathBuf::from("."))
            .canonicalize()
            .unwrap_or_else(|e| {
                eprintln!("Cannot open requested workspace: {e}");
                std::process::exit(2)
            });
        if path.is_file() {
            (
                path.parent().unwrap_or(Path::new(".")).to_owned(),
                Some(path),
            )
        } else {
            (path, None)
        }
    });
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            input::register_keys(cx);
            shell::register(cx);
            cx.bind_keys([
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "cmd-f"
                    } else {
                        "ctrl-f"
                    },
                    Find,
                    None,
                ),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "cmd-s"
                    } else {
                        "ctrl-s"
                    },
                    Save,
                    None,
                ),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "cmd-o"
                    } else {
                        "ctrl-o"
                    },
                    Open,
                    None,
                ),
            ]);
            register_navigation(cx);
            if let Err(e) = windows::launch(root, initial_file, None, entry, cx) {
                eprintln!("Could not open Kitweft: {e}");
                cx.quit();
                return;
            }
            cx.activate(true);
        });
}
