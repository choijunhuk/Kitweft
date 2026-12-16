# Local workflow triggers

The **Triggers** panel watches one selected workspace while Kitweft is open. Adding a rule does not execute commands. Press **Arm** to capture the current metadata and reviewed template text. The first run starts only after a later matching event.

A rule references a named template saved under `~/.kitweft/workflows/`. Every event checks the exact template text again. If it changed or disappeared, the rule pauses before starting another run. Review and arm it again to use the new version. Loading a template elsewhere does not arm rules.

The current trigger kinds are:

- **Interval** at 5 seconds to 24 hours. Missed intervals collapse into one pending run.
- **File change** for one existing regular file inside the workspace. The watcher compares file metadata, including modification time and length. It does not read file content.
- **Git HEAD** by inspecting the selected repository's `.git/HEAD` and `.git/logs/HEAD` metadata. No Git command runs while polling. A Git worktree's `.git` pointer is read once to locate its metadata.
- **Service exited** fires when a service tab reports a process exit, including a nonzero exit. Interactive shells and manually stopped tabs do not emit this event.
- **AI succeeded** fires on a completed Codex turn or a successful provider response in this workspace. Interrupted turns, approval prompts and failed requests do not count. Events carry no prompt or output text.

At most eight rules can be added, two workflows can run concurrently, and intervals and completion events retain at most one pending event. File and Git rules pause for review when the watched target changes during a run, because the app cannot distinguish external edits from workflow changes. Each arm pauses automatically after ten runs to prevent an accidental feedback loop. **Pause** prevents later runs while allowing a current run to finish. A pending run is discarded on pause. The last result and up to 20 run summaries are shown per rule.

A workflow may create files, make network calls, or incur costs after a rule is armed. Review its commands and workspace before pressing **Arm**. File metadata cannot detect a content edit that preserves both size and modification time. Detached processes and sessions that survive app closure are outside this version's lifecycle management. The app must remain open for triggers to fire.

A template with a manual step or breakpoint cannot be armed. Open it in Workflows to review the paused step. An unused conditional branch counts as skipped and does not make a successful run fail.
