//! Numeric transitions only. The effect ledger remains authoritative for external actions.
use super::{Runner, State, Step};
use crate::usage::{Ledger, project_id};
use std::{
    io,
    path::{Path, PathBuf},
};

pub(super) struct Activity {
    path: PathBuf,
    project: i64,
    pub(super) id: i64,
}

impl Activity {
    pub(super) fn start(root: &Path, path: PathBuf) -> io::Result<Self> {
        let db = Ledger::open(&path)?;
        let project = project_id(root);
        db.query(
            "INSERT INTO flow_events(project,step,attempt,event) VALUES(?1,0,0,0)",
            &[project],
        )?;
        let id = db.query("SELECT last_insert_rowid()", &[])?[0];
        Ok(Self { path, project, id })
    }

    fn write(&self, steps: &mut [Step]) -> io::Result<()> {
        let db = Ledger::open_database(&self.path)?;
        db.query("BEGIN IMMEDIATE", &[])?;
        for (index, step) in steps.iter_mut().enumerate() {
            if step.recorded == Some(step.state) {
                continue;
            }
            let event = transition(step);
            let code = step.exit_code.map(i64::from).unwrap_or(i64::MIN);
            db.query("INSERT INTO flow_events(project,flow,step,attempt,event,code,recovered) VALUES(?1,?2,?3,?4,?5,NULLIF(?6,?7),?8)",
                &[self.project,self.id,index as i64+1,step.attempt,event,code,i64::MIN,step.recovered as i64])?;
        }
        db.query("COMMIT", &[])?;
        Ok(())
    }
}

fn transition(step: &Step) -> i64 {
    let previous = step.recorded;
    match step.state {
        State::Pending if previous == Some(State::Running) => 1,
        State::Pending if previous == Some(State::Paused) => 2,
        State::Pending if previous.is_some() => 3,
        State::Pending => 4,
        State::Running => 5,
        State::Passed => 6,
        State::Failed => 7,
        State::Skipped => 8,
        State::Cancelled => 9,
        State::Paused => 10,
        State::RollingBack => 11,
        State::RolledBack => 12,
        State::RollbackFailed => 13,
        State::NeedsReconciliation => 14,
        State::Abandoned => 15,
    }
}

impl Runner {
    pub fn activity_id(&self) -> Option<i64> {
        self.activity.as_ref().map(|a| a.id)
    }
    pub fn activity_label(&self) -> String {
        let mut label = self
            .activity_id()
            .map(|id| format!("flow:{id}"))
            .unwrap_or_default();
        if self.activity_failed {
            label.push_str(" · activity not saved");
        }
        label
    }
    pub(super) fn checkpoint(&mut self) {
        if !self.steps.iter().any(|s| s.recorded != Some(s.state)) {
            return;
        }
        for step in &mut self.steps {
            if step.recorded != Some(step.state) && matches!(transition(step), 3 | 11) {
                step.attempt += 1;
            }
        }
        if !self.activity_failed
            && let Some(activity) = &self.activity
        {
            // Never replay a command to repair a history write.
            self.activity_failed = activity.write(&mut self.steps).is_err();
        }
        for step in &mut self.steps {
            if transition(step) == 1 {
                step.attempt += 1;
            }
            step.recorded = Some(step.state);
        }
    }
}

pub(crate) fn describe(event: i64) -> &'static str {
    match event {
        0 => "started",
        1 => "iteration passed",
        2 => "released",
        3 => "retry queued",
        4 => "queued",
        5 => "started",
        6 => "passed",
        7 => "failed",
        8 => "skipped",
        9 => "cancelled",
        10 => "awaiting approval",
        11 => "rollback started",
        12 => "rolled back",
        13 => "rollback failed",
        14 => "outcome unconfirmed",
        15 => "abandoned",
        _ => "unknown",
    }
}
