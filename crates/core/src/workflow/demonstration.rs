//! Record only explicit Kitweft actions. Never capture input, paths or output.
use super::{MAX_TASKS, Plan};
use crate::extensions::Kind;
use serde_json::json;

const PREFIX: &str = "@kitweft:manual ";
pub fn action(command: &str) -> Option<&str> {
    command.strip_prefix(PREFIX)
}

const BUILT_INS: [(Kind, &str); 7] = [
    (Kind::Code, "Open workspace in VS Code"),
    (Kind::Godot, "Open workspace in Godot"),
    (
        Kind::Blender,
        "Choose a project file and open it in Blender",
    ),
    (Kind::CraftAnything, "Run Craft Anything doctor"),
    (
        Kind::Unity,
        "Open the workspace in the matching Unity Editor",
    ),
    (Kind::Docker, "Inspect the Docker CLI version"),
    (Kind::Compose, "Inspect the Docker Compose version"),
];

pub fn preview_kind(step: &super::Step) -> Option<Kind> {
    if step.recovered
        || step.state != super::State::NeedsReconciliation
        || !step.started
        || !step.task.manual
        || step.task.effect != super::Effect::ExternalTransmission
    {
        return None;
    }
    let name = action(&step.task.command)?;
    BUILT_INS
        .into_iter()
        .find_map(|(kind, label)| (label == name).then_some(kind))
}

#[derive(Default)]
pub struct Recording(Vec<&'static str>);
impl Recording {
    pub fn steps(&self) -> &[&'static str] {
        &self.0
    }
    pub fn append(&mut self, kind: &Kind) -> Result<(), &'static str> {
        if self.0.len() >= MAX_TASKS {
            return Err("Recording full. No further actions recorded.");
        }
        let description = BUILT_INS
            .into_iter()
            .find_map(|(known, label)| (&known == kind).then_some(label))
            .ok_or("Custom action excluded from recording")?;
        self.0.push(description);
        Ok(())
    }
    pub fn draft(&self) -> Result<String, String> {
        if self.0.is_empty() {
            return Err("No supported actions recorded".into());
        }
        let tasks=self.0.iter().enumerate().map(|(i,description)|{
            let needs=if i==0{vec![]}else{vec![format!("demo_{i}")]};
            json!({"id":format!("demo_{}",i+1),"command":format!("{PREFIX}{description}"),"manual":true,"needs":needs,"effect":"external-transmission"})
        }).collect::<Vec<_>>();
        let text =
            serde_json::to_string_pretty(&json!({"tasks":tasks})).map_err(|e| e.to_string())?;
        Plan::parse(&text)?;
        Ok(text)
    }
}
