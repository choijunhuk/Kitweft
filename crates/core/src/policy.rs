//! Per-workspace deny rules. Absence of a block never replaces explicit action approval.
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actor {
    Everyone,
    User,
    Role,
    Extension,
    Automation,
}
pub const ACTORS: [Actor; 5] = [
    Actor::Everyone,
    Actor::User,
    Actor::Role,
    Actor::Extension,
    Actor::Automation,
];
impl Actor {
    pub fn label(self) -> &'static str {
        match self {
            Self::Everyone => "Everyone",
            Self::User => "User",
            Self::Role => "Mission roles",
            Self::Extension => "Extensions",
            Self::Automation => "Automation",
        }
    }
    fn rule(self, action: Action) -> String {
        let key = action.key();
        match self {
            Self::Everyone => key.into(),
            Self::User => format!("user/{key}"),
            Self::Role => format!("role/{key}"),
            Self::Extension => format!("extension/{key}"),
            Self::Automation => format!("automation/{key}"),
        }
    }
    pub fn applies(self, action: Action) -> bool {
        match self {
            Self::Everyone => true,
            Self::User => !matches!(
                action,
                Action::External | Action::Workflow | Action::DelegatedEdit
            ),
            Self::Role => matches!(
                action,
                Action::Agent | Action::Transfer | Action::Memory | Action::DelegatedEdit
            ),
            Self::Extension => matches!(action, Action::External | Action::Transfer),
            Self::Automation => matches!(action, Action::Workflow | Action::Transfer),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    EditorRead,
    EditorWrite,
    Shell,
    Workflow,
    Agent,
    AgentWrite,
    DelegatedEdit,
    SharedWrite,
    RemoteShell,
    Secret,
    External,
    LanguageServer,
    Debugger,
    RemoteAccess,
    RemoteWrite,
    Transfer,
    Memory,
}
pub const ACTIONS: [Action; 17] = [
    Action::EditorRead,
    Action::EditorWrite,
    Action::Shell,
    Action::Workflow,
    Action::Agent,
    Action::AgentWrite,
    Action::DelegatedEdit,
    Action::SharedWrite,
    Action::RemoteShell,
    Action::Secret,
    Action::External,
    Action::LanguageServer,
    Action::Debugger,
    Action::RemoteAccess,
    Action::RemoteWrite,
    Action::Transfer,
    Action::Memory,
];
impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::EditorRead => "Editor file reads and search",
            Self::EditorWrite => "Editor saves and replacements",
            Self::Shell => "Terminals and service commands",
            Self::Workflow => "Workflow and trigger commands",
            Self::Agent => "AI requests",
            Self::AgentWrite => "Codex workspace edits",
            Self::DelegatedEdit => "Delegated worktree edits",
            Self::SharedWrite => "Shared workspace publishing",
            Self::RemoteShell => "Remote SSH terminals",
            Self::Secret => "Secret injection",
            Self::External => "External tool launches",
            Self::LanguageServer => "Language server startup",
            Self::Debugger => "Debug adapter startup",
            Self::RemoteAccess => "Git remote and GitHub connections",
            Self::RemoteWrite => "Push and GitHub changes",
            Self::Transfer => "Outbound data handoff",
            Self::Memory => "Local handoff notes",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::EditorRead => "editor_read",
            Self::EditorWrite => "editor_write",
            Self::Shell => "shell",
            Self::Workflow => "workflow",
            Self::Agent => "agent",
            Self::AgentWrite => "agent_write",
            Self::DelegatedEdit => "delegated_edit",
            Self::SharedWrite => "shared_write",
            Self::RemoteShell => "remote_shell",
            Self::Secret => "secret",
            Self::External => "external",
            Self::LanguageServer => "lsp",
            Self::Debugger => "debugger",
            Self::RemoteAccess => "remote",
            Self::RemoteWrite => "remote_write",
            Self::Transfer => "transfer",
            Self::Memory => "memory",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    root: PathBuf,
    file: PathBuf,
    previous: Value,
}
impl Rules {
    pub fn load(root: &Path) -> io::Result<Self> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::other("No absolute user settings folder"))?;
        Self::at(root, &home.join(".kitweft/policies"))
    }
    fn at(root: &Path, dir: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() || dir.is_symlink() {
            return Err(io::Error::other("Invalid permission scope"));
        }
        let root_name = root.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Permission settings require a UTF-8 workspace path",
            )
        })?;
        let file = dir.join(format!("{}.json", crate::usage::path_id(&root)));
        let previous = crate::catalog::details(&file)?;
        if previous != json!({}) || file.try_exists()? {
            let valid = previous["blocked"].as_array().is_some_and(|keys| {
                keys.iter().all(|v| {
                    ACTORS.iter().any(|actor| {
                        ACTIONS.iter().any(|a| {
                            actor.applies(*a) && v.as_str() == Some(actor.rule(*a).as_str())
                        })
                    })
                })
            });
            if previous["version"] != 1 || previous["root"].as_str() != Some(root_name) || !valid {
                return Err(io::Error::other(
                    "Workspace permission file is invalid or belongs to another project",
                ));
            }
        }
        Ok(Self {
            root,
            file,
            previous,
        })
    }
    pub fn blocked(&self, action: Action) -> bool {
        self.blocked_for(Actor::Everyone, action)
    }
    pub fn blocked_for(&self, actor: Actor, action: Action) -> bool {
        let key = actor.rule(action);
        self.previous["blocked"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|v| v == &key))
    }
    pub fn toggle(&self, action: Action) -> io::Result<Self> {
        self.toggle_for(Actor::Everyone, action)
    }
    pub fn toggle_for(&self, actor: Actor, action: Action) -> io::Result<Self> {
        if !actor.applies(action) {
            return Err(io::Error::other("Invalid subject and permission"));
        }
        if self.file.with_extension("lock").is_symlink()
            || self.file.parent().is_none_or(Path::is_symlink)
        {
            return Err(io::Error::other("Invalid permission store"));
        }
        let key = actor.rule(action);
        let mut blocked = self.previous["blocked"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if self.blocked_for(actor, action) {
            blocked.retain(|v| v != &key);
        } else {
            blocked.push(json!(key));
        }
        crate::catalog::update_file(&self.file, |data| {
            if *data != self.previous {
                return Err(io::Error::other(
                    "Permissions changed. Reload before applying.",
                ));
            }
            *data = json!({"version":1,"root":self.root,"blocked":blocked});
            Ok(())
        })?;
        Self::at(&self.root, self.file.parent().unwrap())
    }
    #[cfg(test)]
    fn check(&self, action: Action) -> io::Result<()> {
        self.check_for(Actor::User, action)
    }
    pub fn denies(&self, actor: Actor, action: Action) -> bool {
        self.blocked(action) || self.blocked_for(actor, action)
    }
    pub fn main_checkout(&self) -> io::Result<Option<Self>> {
        let common = crate::catalog::repository(&self.root);
        let Some(main) = common.as_deref().and_then(Path::parent) else {
            return Ok(None);
        };
        if main == self.root || !main.join(".git").is_dir() {
            return Ok(None);
        }
        let dir = self
            .file
            .parent()
            .ok_or_else(|| io::Error::other("Policy directory missing"))?;
        Self::at(main, dir).map(Some)
    }
    fn check_for(&self, actor: Actor, action: Action) -> io::Result<()> {
        if actor == Actor::Everyone || !actor.applies(action) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Unsupported permission subject",
            ));
        }

        if self
            .main_checkout()?
            .is_some_and(|main| main.denies(actor, action))
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} blocked by the main checkout", action.label()),
            ));
        }
        if self.denies(actor, action) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} blocked in workspace permissions", action.label()),
            ));
        }
        Ok(())
    }
}

pub fn check(root: &Path, action: Action) -> io::Result<()> {
    let actor = match action {
        Action::External => Actor::Extension,
        Action::Workflow => Actor::Automation,
        Action::DelegatedEdit => Actor::Role,
        _ => Actor::User,
    };
    check_for(root, actor, action)
}
pub fn check_for(root: &Path, actor: Actor, action: Action) -> io::Result<()> {
    Rules::load(root)?.check_for(actor, action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn actor_rules_survive_other_edits_and_never_override_global_denial() {
        let root = std::env::temp_dir().join(format!("kw-actor-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let rules = Rules::at(&root, &root.join("settings")).unwrap();
        assert!(rules.check_for(Actor::Role, Action::AgentWrite).is_err());
        rules.check_for(Actor::Extension, Action::Transfer).unwrap();
        let role = rules.toggle_for(Actor::Role, Action::Transfer).unwrap();
        assert!(role.check_for(Actor::Role, Action::Transfer).is_err());
        role.check_for(Actor::User, Action::Transfer).unwrap();
        let all = role.toggle(Action::Transfer).unwrap();
        let only_global = all.toggle_for(Actor::Role, Action::Transfer).unwrap();
        assert!(
            only_global
                .check_for(Actor::Role, Action::Transfer)
                .is_err()
        );
        assert!(
            only_global
                .check_for(Actor::User, Action::Transfer)
                .is_err()
        );
        assert!(
            only_global
                .check_for(Actor::Extension, Action::Transfer)
                .is_err()
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn deny_is_scoped_fail_closed_and_requires_a_fresh_review() {
        let tmp = std::env::temp_dir().join(format!("kw-policy-{}", std::process::id()));
        let dir = tmp.join("rules");
        let a = tmp.join("a");
        let b = tmp.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let first = Rules::at(&a, &dir).unwrap();
        assert!(!dir.exists());
        let blocked = first.toggle(Action::AgentWrite).unwrap();
        assert!(blocked.check(Action::AgentWrite).is_err());
        blocked.check(Action::Agent).unwrap();
        Rules::at(&b, &dir)
            .unwrap()
            .check(Action::AgentWrite)
            .unwrap();
        assert!(first.toggle(Action::Shell).is_err());
        let link = a.join(".git/worktrees/other");
        fs::create_dir_all(&link).unwrap();
        fs::write(link.join("commondir"), "../..").unwrap();
        fs::write(link.join("gitdir"), b.join(".git").to_str().unwrap()).unwrap();
        fs::write(b.join(".git"), format!("gitdir: {}", link.display())).unwrap();
        assert!(
            Rules::at(&b, &dir)
                .unwrap()
                .check(Action::AgentWrite)
                .is_err()
        );
        Rules::at(&b, &dir).unwrap().check(Action::Agent).unwrap();
        blocked
            .toggle(Action::AgentWrite)
            .unwrap()
            .check(Action::AgentWrite)
            .unwrap();
        fs::write(&blocked.file, "{}").unwrap();
        assert!(Rules::at(&a, &dir).is_err());
        assert!(blocked.toggle(Action::AgentWrite).is_err());
        fs::remove_dir_all(tmp).unwrap();
    }
}
