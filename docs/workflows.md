# Local workflows

Kitweft runs a workflow only after you press **Run** or pass `--run` to its CLI. Opening a project, loading a template, and validating JSON do not start commands.

On Home, choose **Review step** to open the exact paused, unresolved or
interrupted step. Kitweft checks the current run, task ID, attempt and state.
If the run changed, reopen the current item. Viewing the step never resumes
it. Use **Back to workflow** to return to the editor. Saved external outcomes
remain available through **Review outcomes**.

Use the `flow:` ID in the desktop, CLI or trigger history to find the same run under **Project activity**. Step numbers follow the task list. Each repetition, retry or rollback gets a new attempt number. The activity log stores transitions, exit codes and recovery flags without commands, task names, terminal output or approval text. A started step without a final event has no confirmed outcome. External actions still require the separate reconciliation record.

A workflow contains 1 to 64 tasks. Each task has a unique `id`, a single-line `command`, and optional `needs` IDs. The graph must not contain cycles. `on` selects `success` (default), `failure`, or `always` after all named predecessors finish. A failure step needs at least one predecessor. Skipped or cancelled predecessors never launch dependents. Set `"manual": true` for an approval step or `"breakpoint": true` to inspect a step before its command starts. The desktop app pauses there until you choose **Resume this step** or **Cancel**.

```json
{
  "tasks": [
    {"id": "test", "command": "cargo test"},
    {"id": "build", "command": "cargo build", "needs": ["test"]},
    {"id": "report", "command": "printf 'Tests failed\\n'", "needs": ["test"], "on": "failure"}
  ]
}
```

The **Nodes and dependencies** panel reads the current JSON whenever it changes. Choose **Add node** or **Edit node** to change an ID, command and comma-separated dependencies. Renaming an ID updates its references. Removing a node requires confirmation and removes incoming dependency links. **Undo node edit** restores the previous JSON once. Set `on`, `retryable`, `manual`, `breakpoint`, `repeat`, `repeatable`, and `rollback` through direct JSON editing; node edits preserve those fields. Extra fields in the document and other nodes are preserved. If the JSON changes after a node is selected, select that node again before saving the form.

The app checks the JSON before execution and runs up to three ready tasks together. Select a task to read its bounded output. **Retry failed task** requires `"retryable": true` on that task. A cancelled dependent that might already have run also requires this flag. Retrying is rejected if a dependent already completed, since its previous result may no longer apply. Review file writes, network operations, deployments, and other side effects before opting in. **Cancel** stops the processes Kitweft started and prevents pending tasks from launching.

`"repeat": 2` through `10` requires `"repeatable": true`. Every iteration must finish successfully before dependents start. Repeated tasks cannot also pause, retry, or declare rollback. Review commands for safe repetition before opting in. A task that completed exactly once may declare a single-line `"rollback"` command. After the run ends, **Preview rollback** shows that exact command and **Confirm rollback** runs it once. Kitweft rejects rollback while work remains active, when a dependent already ran, or after an uncertain result. Rollback is a user-supplied command and may not fully reverse external changes.

Declare `"effect": "external-transmission"`, `"deployment"`, or `"payment"` for commands that can affect external systems. The default is `"local"`; review this category before running because Kitweft cannot infer a shell command's effects. These tasks and their descendants cannot opt in to repeat, retry, or rollback. Automation transfer permission is checked before an external command starts. After an external command exits, errors, or reaches the 60-second limit, its outcome remains **NeedsReconciliation** regardless of the local exit code. Check the external system independently, enter a brief non-secret evidence note, then confirm observed success or failure. Every dependent command pauses for explicit review before it starts. **Keep unknown and stop dependents** records an unresolved result without launching downstream work. Before an external command starts, Kitweft records a private project-scoped outcome marker under `~/.kitweft/workflow-effects/`. It contains task ID, effect category, status, and fingerprints for the command and workflow, without command text or evidence. Unknown, abandoned, and confirmed outcomes survive app restarts. Opening the same workflow restores that outcome and never replays the external command. Another workflow using the same task ID, or a changed command, cannot inherit that result. Use the desktop outcome list or CLI to reconcile an unknown or abandoned result, then explicitly reset a confirmed result before a new execution. A reset never starts a command.

Commands run in the selected workspace through the system shell. Review the commands before running. Shell commands can modify files, use network access, or incur costs. This version does not provide a sandbox for workflow commands.

## Headless CLI

Build the CLI without opening the app.

```sh
cargo build --locked -p kitweft-core --bin kitweft-flow
```

Validate a named file. `--root` and `--file` are required.

```sh
./target/debug/kitweft-flow --root /path/to/project --file /path/to/flow.json
```

Run it explicitly.

```sh
./target/debug/kitweft-flow --root /path/to/project --file /path/to/flow.json --run
```

Inspect and reconcile external outcomes after a crash. Evidence is read from standard input and is not stored in the marker. Confirm success or failure only after independently checking the external system. The reset command accepts only a confirmed success or failure and permits a later explicit **Run** to execute the command again. It starts no command itself.

```sh
./target/debug/kitweft-flow --root /path/to/project --list-effects
printf '%s\n' 'Checked the external receipt independently' | ./target/debug/kitweft-flow --root /path/to/project --reconcile send --outcome success --evidence-stdin
./target/debug/kitweft-flow --root /path/to/project --reset-effect send --confirm-new-execution
```

The CLI prints each task's status, exit code and captured output. Exit status is `0` when no task fails or is cancelled, including conditional steps skipped as intended. It is `1` when a task fails, `2` for invalid input, `3` when a manual step, breakpoint, or external outcome needs review, and `130` after Ctrl+C. The CLI exits when review is needed and names the task that needs attention. It cannot reconcile an external outcome as part of `--run`; use the separate command above or the desktop outcome panel. The CLI validates at most 64 KiB of JSON. Terminal output retains the last 1,000 lines per task. The current runner restores recorded external outcomes but does not restore local command processes or logs after its process exits.

## User templates

The app saves explicitly named templates under `~/.kitweft/workflows/`. Template names use letters, digits, `_` and `-`. Saving validates the graph and refuses to replace an existing template. Loading requires a second confirmation before replacing the editor. After loading, press **Validate** and then **Run** to execute it.

Templates may contain commands and paths. Avoid secrets in saved templates.

## Local instructions

The desktop **Draft workflow** button recognizes short instructions in English and Korean. For example, `rust check + lint then test` and `검사 + 린트 후 테스트` run the two checks before the test. Rust supports build, test, check, lint and formatting checks. npm supports build and test when the matching scripts are declared. Specify the toolchain if both manifests exist. Unknown words and repeated actions are rejected. Only the fixed command list can populate a draft. Project scripts can still run arbitrary code when you explicitly run a workflow.

Drafting does not execute commands. **Undo last edit** returns to the JSON before the first consecutive draft, unless the user edited that draft. Validate the current JSON before running it. A manual step or breakpoint requires the desktop to resume. The foreground CLI exits with code 3 for an approval pause and code 1 if an independent step failed.

## Foreground supervision

`kitweft-supervise --root PROJECT --command COMMAND --run` supervises one explicitly selected foreground command. The optional `--restarts` accepts zero through three restarts after failure. `--idle-seconds` accepts 1–3600 and stops a process after that period without output. A quiet server can still be busy. PID, attempt number and exit status are reported. Ctrl+C requests cancellation. Idle termination returns 124. The supervisor holds the same per-project command lock as the desktop for the full retry cycle. This command does not install a startup item or detach a background daemon. Avoid literal secrets in command arguments or output.

## Interactive CLI approvals

Add `--interactive` to `--run` in a real terminal to keep a paused run alive. The CLI prints the completed prerequisites, the next command and an exact response with a code for this pause. Typing that response resumes the named step. Other input cancels it. Redirected input is rejected before launch. Without interactive mode, a paused run ends and cannot be resumed from another process. Check earlier effects before restarting a plan.

The isolated POSIX check `cargo test --locked -p kitweft-core --test policy interactive_approval_uses_real_pty` exercises a temporary pseudo-terminal after the debug CLI is built. It never opens a desktop window.

## Versions and exchange

Enter a label such as `personal/build@1`, `team/build@2` or `community/check@3`. Save writes a new local file for that exact scope, name and positive version. A prior version stays available in the template list. To return to earlier commands, load the older entry and review the replacement. Triggers refer to the exact stored file and do not switch to a newly saved version.

**Copy version** prepares the current editor text as portable JSON with a version label. It checks outbound transfer policy and rejects recognized credential patterns. Inspect commands, paths and private content before copying. These checks cannot identify every secret. A label conveys neither trust nor authorization. The clipboard may be shared by the operating system.

**Preview clipboard** displays the captured commands without installing or running them. Confirming replaces the current editor and earlier run results. If the draft or run changes, review again. Save explicitly to keep an imported version. Validate separately before running.
