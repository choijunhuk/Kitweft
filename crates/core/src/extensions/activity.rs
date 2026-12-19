//! Local receipts for confirmed tool requests. The table contains numeric fields only.
use super::{Discovery, Kind, Outcome, Plan};
use crate::{
    policy::{self, Action, Actor},
    usage::{Ledger, project_id},
};
use std::{io, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Direct,
    Workflow,
}

fn ensure(db: &Ledger) -> io::Result<()> {
    db.query("CREATE TABLE IF NOT EXISTS tool_activity(id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL, stamp INTEGER NOT NULL DEFAULT (CAST(strftime('%s','now') AS INTEGER)), workflow INTEGER NOT NULL, kind INTEGER NOT NULL, target INTEGER NOT NULL, operation INTEGER NOT NULL, outcome INTEGER)", &[])?;
    db.query(
        "CREATE INDEX IF NOT EXISTS tool_activity_project ON tool_activity(project,id)",
        &[],
    )?;
    Ok(())
}

fn kind_code(kind: &Kind) -> i64 {
    match kind {
        Kind::Code => 1,
        Kind::Godot => 2,
        Kind::Blender => 3,
        Kind::CraftAnything => 4,
        Kind::Rea => 5,
        Kind::Custom(_) => 6,
        Kind::ProjectMcp(..) => 7,
        Kind::ManualMcp(..) => 12,
        Kind::Unity => 8,
        Kind::Docker => 9,
        Kind::Compose => 10,
    }
}

fn begin(db: &Ledger, plan: &Plan, origin: Origin) -> io::Result<i64> {
    let operation = match plan.discovery {
        Discovery::Mcp => 3,
        Discovery::Pixels => 5,
        Discovery::Capabilities => 2,
        Discovery::None if plan.inspect => 1,
        Discovery::None => 0,
    };
    insert(
        db,
        &plan.cwd,
        origin,
        kind_code(&plan.kind),
        plan.target_id(),
        operation,
    )
}
pub(super) fn insert(
    db: &Ledger,
    root: &Path,
    origin: Origin,
    kind: i64,
    target: i64,
    operation: i64,
) -> io::Result<i64> {
    ensure(db)?;
    db.query(
        "INSERT INTO tool_activity(project,workflow,kind,target,operation) VALUES(?1,?2,?3,?4,?5)",
        &[
            project_id(root),
            i64::from(origin == Origin::Workflow),
            kind,
            target,
            operation,
        ],
    )?;
    db.query("SELECT last_insert_rowid() WHERE changes()=1", &[])?
        .first()
        .copied()
        .ok_or_else(|| io::Error::other("Tool approval record unavailable"))
}

fn authorize(plan: &Plan, file: &Path, input: &str, origin: Origin) -> io::Result<()> {
    if origin == Origin::Workflow {
        policy::check_for(&plan.cwd, Actor::Automation, Action::Workflow)?;
        policy::check_for(&plan.cwd, Actor::Automation, Action::Transfer)?;
    }
    policy::check_for(&plan.cwd, Actor::User, Action::Transfer)?;
    policy::check_for(&plan.cwd, Actor::Extension, Action::External)?;
    policy::check_for(&plan.cwd, Actor::Extension, Action::Transfer)?;
    super::revalidate(plan, file, input)
}

pub struct Execution {
    pub result: io::Result<Outcome>,
    pub receipt: Option<i64>,
}

pub fn execute(plan: Plan, file: &Path, input: &str, origin: Origin) -> Execution {
    execute_in(Ledger::local().ok().as_ref(), plan, file, input, origin)
}

pub(super) fn execute_in(
    db: Option<&Ledger>,
    plan: Plan,
    file: &Path,
    input: &str,
    origin: Origin,
) -> Execution {
    let Some((db, id)) = db.and_then(|db| begin(db, &plan, origin).ok().map(|id| (db, id))) else {
        return Execution {
            result: Err(io::Error::other(
                "Blocked before launch: could not record local approval",
            )),
            receipt: None,
        };
    };
    let (result, state) = match authorize(&plan, file, input, origin) {
        Err(e) => (Err(e), 1),
        Ok(()) => {
            let result = super::launch(plan);
            let state = match &result {
                Ok(Outcome::Launched(_)) => 2,
                Ok(Outcome::Report(_)) => 3,
                Err(_) => 4,
            };
            (result, state)
        }
    };
    // The command may already have started. A failed receipt update must never retry it.
    let receipt = finish(db, id, state).then_some(id);
    Execution { result, receipt }
}

pub(super) fn finish(db: &Ledger, id: i64, state: i64) -> bool {
    db.query(
        "UPDATE tool_activity SET outcome=?1 WHERE id=?2 AND outcome IS NULL",
        &[state, id],
    )
    .and_then(|_| db.query("SELECT changes()", &[]))
    .is_ok_and(|updated| updated == [1])
}

pub fn recent(root: &Path) -> io::Result<Vec<String>> {
    recent_in(&Ledger::local()?, root)
}

pub(super) fn recent_in(db: &Ledger, root: &Path) -> io::Result<Vec<String>> {
    ensure(db)?;
    let rows=db.query_all(
        "SELECT id,CAST(strftime('%Y%m%d',stamp,'unixepoch') AS INTEGER),
         CAST(strftime('%H%M%S',stamp,'unixepoch') AS INTEGER),workflow,kind,target,operation,COALESCE(outcome,0)
         FROM tool_activity WHERE project=?1 ORDER BY id DESC LIMIT 50",
        &[project_id(root)],
    )?;
    rows.into_iter()
        .map(|row| {
            let [id, date, time, workflow, kind, target, operation, outcome] = row.as_slice()
            else {
                return Err(io::Error::other("Invalid tool activity record"));
            };
            let stamp = format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
                date / 10000,
                date / 100 % 100,
                date % 100,
                time / 10000,
                time / 100 % 100,
                time % 100
            );
            let origin = if *workflow == 1 {
                "Workflow → user"
            } else {
                "User"
            };
            let tool = match kind {
                1 => "VS Code",
                2 => "Godot",
                3 => "Blender",
                4 => "Craft Anything",
                5 => "REA",
                6 => "Custom tool",
                7 => "Project MCP",
                8 => "Unity Editor",
                9 => "Docker CLI",
                10 => "Docker Compose",
                11 => "Figma",
                12 => "Manual MCP",
                _ => "Unknown",
            };
            let action = match operation {
                0 => "launch",
                1 => "inspect",
                2 => "capabilities",
                3 => "MCP discovery",
                4 => "file link",
                5 => "PNG comparison",
                _ => "unknown",
            };
            let status = match outcome {
                1 => "blocked before launch",
                2 => "started",
                3 => "report received",
                4 => "execution failed",
                5 => "open requested",
                _ => "outcome unconfirmed",
            };
            Ok(format!(
                "#{id} · {stamp} · {origin} approved · {tool} {target:016x} · {action} · {status}"
            ))
        })
        .collect()
}
