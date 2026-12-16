# Kitweft

[한국어](README.ko.md) · [Product specification](docs/Kitweft.md)

![Kitweft — Your entire development ecosystem. One place.](docs/brand/banner.svg)

Kitweft is a local Rust workspace for editing code, reviewing Git changes and managing projects, services and AI sessions.

**[Download for Apple Silicon Mac (ZIP)](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev/Kitweft-macos-universal-preview.zip)** · [Release notes and SHA-256](https://github.com/choijunhuk/Kitweft/releases/tag/v0.1.0-dev) · **Limited macOS preview** for Apple Silicon. The app uses an ad hoc signature and has no Apple notarization. macOS may block it. Windows, Linux and Intel Mac runtime testing is pending.

[Rust installer and rollback](docs/packaging.md#local-installation-and-recovery) · [Release status](docs/site/index.html) · [Build and package](docs/packaging.md) · [Verification record](docs/verification.md)

![Kitweft on macOS with split Rust editors and a live Git terminal](docs/site/assets/workspace-en.png)

[View the 8.5-second walkthrough · switch files, split the editor and inspect Git status](docs/site/assets/workspace-en.gif)

[Signed GitHub extension catalogs](docs/extensions.md#github-extension-catalog) · [Role-based suggestions](docs/usage.md#match-a-saved-role-to-a-task) · [Service recovery](docs/supervisor.md#find-background-services-after-reopening-kitweft) · [Update checks](docs/updates.md)

Use **Include folder** to add a specific folder inside an excluded tree. **Reconnect** restores notes and groups after a move. A complete rescan can suggest a unique matching directory on the same volume. Check the suggested path before saving. Copies, ambiguous matches and filesystems without stable identity may need manual selection. Permissions and activity history stay bound to their original paths. **Scope checks** reads the local harness records for the selected workspace.

[AI connections](docs/agents.md) · [Permissions](docs/permissions.md) · [Workflows](docs/workflows.md) · [Triggers](docs/triggers.md) · [External tools](docs/extensions.md) · [Secrets](docs/vault.md) · [Benchmarks](docs/benchmarks.md)

Open **Project overview** from the toolbar or Commands. **Trust & inspect Git** reads the local tracking branch and previews up to 12 changed paths without replacing the open editor. Ahead and behind counts use the last fetched refs. Recent pull requests come from the last GitHub refresh in Remotes. The overview also links to local service sessions, active agents and pending approvals.

Use Tab and Shift+Tab to move between controls. Press Enter on a focused button to activate it. The language button cycles through English, Korean, Japanese and Simplified Chinese. The first launch follows the system language when supported. Some status messages and tool output remain in English.

Press Cmd+K on macOS or Ctrl+K on Windows and Linux to search **Commands** by English or translated names. Escape closes the search. In Projects, **Parent** links a folder to another project. Clear the value to unlink it. The visible project list refreshes every 30 seconds, or every two minutes in low-resource mode.

In Commands, use `#` to filter open files, terminals, services and mission roles in this window. The explorer sidebar shows pending approvals and interrupted work first. Switching to a terminal never runs its command again.

In Commands, type `@` to search recent projects. Use ↑ and ↓ to select a result, Enter to open it, and Esc to cancel. Selecting Services only opens its controls.

**Workspace return** separates saved counts from sessions still running in this window. Select a live session by identity, restore saved tabs, or review service profiles, Codex sessions and extensions. A closed shell needs an explicit new start.

**Remember tabs** records saved file paths and the active tab. **Restore tabs** reopens them without saving drafts or replaying shell commands.

Choose **Split right** on another tab to edit two files. Select text and press Cmd/Ctrl+Shift+L to edit up to 500 occurrences. In saved Rust files, use the trust-labeled actions for definitions, references, completions and single-file rename. **Update local index** builds an optional SQLite search index. It stores hashes instead of plaintext. Hashing does not encrypt the index.

[Editor](docs/editor.md) · [IDE bridge](docs/ide-bridge.md) · [Harness library](docs/harness-library.md) · [Usage](docs/usage.md) · [Background services](docs/supervisor.md) · [Startup order](docs/service-chains.md) · [Release assets](docs/release-assets.md) · [Settings recovery](docs/updates.md)

In **Projects**, choose **Log days** and **Cache days** to set separate review periods. Both default to 30 days. **Size** reports bytes older than these periods by modification date. It never deletes files. The list shows when you last opened a project from Projects. Size also reports the most recent file modification it found outside recognized caches, logs and Git metadata.

## Run locally

Install Rust via rustup and your operating system's native build tools. The pinned toolchain is selected in this directory. On Apple Silicon the development build uses Xcode and runtime Metal shaders.

```sh
cargo run --locked -p kitweft-desktop -- /path/to/project
```

On macOS, build with `cargo xtask macos-dev` or use `cargo xtask macos-dev --universal` with both Rust targets installed. Neither build command opens a window. When ready, open `target/debug/Kitweft.app` for a local app bundle. It uses an ad hoc signature and has not been notarized.

Choose **Open folder** or pass a file path at launch. Select a UTF-8 file to edit directly. Enter inserts a new line. Use Cmd/Ctrl+S to save, Cmd/Ctrl+Z to undo and Cmd/Ctrl+Shift+Z to redo. **Revert** restores the last saved buffer and can be undone. The editor preserves untouched line endings. Save is blocked during composition or after external modifications. Copy your draft before reloading a conflicting file.

Use **Trust & inspect Git** only with a trusted repository. System Git can invoke configured filters. **Stage** and **Unstage** change the index for one entire file, never commit or push. Mixed changes require manual review to protect content unique to the index. Untracked files may have no diff until staged. Choose **Refresh** after external changes.

## Projects, diagnostics and version control

- **Projects** scans the selected folder on demand, skips generated directories and symlinks, and groups linked Git worktrees. Edit **Group** to override the label or leave it blank to restore automatic grouping. Scans stop at 10,000 folders. Group overrides live in `~/.kitweft/groups.json`.
- **Environment** lets you [review a project version change](docs/environment.md#project-versions-and-shared-tool-installations) separately from installing or removing shared tools.
- **Shared files** supports [live editing or viewing](docs/sharing.md#live-editing-in-a-trusted-shared-folder) of one document on a trusted filesystem. Editing publishes changes automatically. Local project saves remain explicit.
- Open a [remote development terminal](docs/sharing.md#remote-development-terminal) under **Shared files** using a trusted OpenSSH host and an absolute POSIX project folder.
- Combine search terms such as `stack:rust tag:backend` in **Projects**. Stack labels and tags match exactly, ignoring case. Use hyphens for spaces in stack names, as in `stack:react-native`. Search parts of other fields with `path:`, `group:`, `parent:` and `note:`.
- **Remember** bookmarks the current folder and saved file path in `~/.kitweft/last-workspace.json`. Starting without a path can restore that location. It does not save unsaved content, reopen shells or rerun commands. **Harness status** reads the installed personal harness and **Read handoff** requests an existing handoff.
- **Find** or Cmd/Ctrl+F searches in the current file. Rust, Python, JS/TS and Markdown have line-based syntax colors. Only use **Trust & diagnose Rust** in a trusted project. It starts rust-analyzer on saved Rust source, which can run project build code.
- **Hunks** and **Staged hunks** select changes within an existing text file. **Branches & commit** supports local branches and a review of the entire index before committing. Re-review if the index or branch changes. Repositories with signing or commit hooks require the Git CLI for commits.
- **History → Review stash** previews tracked changes before saving them. [Restore a stash](docs/integration.md#save-and-restore-tracked-work) to a clean checkout with a separate confirmation. Git keeps the saved entry.
- **Remotes & GitHub** supports Clone into a new child folder, Fetch, fast-forward Pull, reviewed Push and PR/check lookup using existing Git and gh credentials. Inspect the destination, branch and commit before confirming. A timed-out Clone may leave files for manual inspection.

## Terminals and services

Choose an external editor and new shell defaults per project in [IDE bridge](docs/ide-bridge.md#project-preferences). By default, **Start shell** opens `/bin/sh` on Unix or `cmd.exe` through ConPTY on Windows in the workspace root. Use **+ Shell** for another tab, Enter or **Send** for one line, and Ctrl+C or **Interrupt** to interrupt a foreground command. **Hide** keeps tabs running. Close a tab to end its shell. Switching roots is blocked while sessions are active.

In a local interactive shell choose **Describe a command**, type a short English or Korean request, then choose **Draft command**. Try `show changes`, `recent commits`, `current branch`, `current directory` or `Rust check then run tests`. Build and test commands use detected Cargo or npm profiles. Prefix with `rust` or `npm` in mixed projects. Use Workflows for parallel steps. This local translator uses fixed commands and never contacts an AI provider. It leaves existing input intact. Review the draft and the shell's current directory before pressing **Send**. Project scripts can execute code.

On macOS and Linux with tmux installed, **Workspace return → Open persistent shell** starts or joins a dedicated project shell. **Reconnect persistent shell** only attaches to a surviving session. Closing the tab or quitting Kitweft detaches the client and leaves commands running. Type `exit` to end the shell. The session retains its original environment, including any secrets you supplied. Use the same project path and user account. Moving the project or rebooting may prevent reconnection. Broadcast and AI log handoff are disabled for these tabs. The transcript may include repeated lines when tmux redraws.

**Services** can load common project profiles into the command field. It runs an explicitly entered foreground command in a separate process group. **Logs** shows bounded output. **Stop** targets only the app-owned group. **Reuse** copies a finished command back into the field without executing it. TCP listener detection currently requires Unix `lsof`. Commands stay in memory and are visible in the UI. Do not enter secrets.

The current terminal is a line-oriented PTY with a plain text transcript. It supports up to 1,023 bytes per submitted line and retains the last 1,000 rows with up to 4,096 characters per row. Full-screen TUI rendering and recovery of ordinary closed shells are unsupported. Windows ConPTY is compile-checked only.

## AI sessions and usage

**Codex** reads recent local sessions for this workspace. **Usage** requests account usage windows. Session tokens appear when a matching turn reports them. **Ask** requests read-only access. **Edit project** allows workspace changes, which may happen without individual prompts. Some commands require an explicit decision and may run outside the sandbox. Review each request. **Interrupt** requests cancellation. Open a conversation to load a summary of the latest 12 turns. Use **Load older turns** for earlier pages. Individual responses are limited to 4 MiB.

**AI providers** supports individual requests through Claude Code, Gemini CLI, OpenCode, Aider and Ollama. Check [capabilities and billing](docs/agents.md) before sending.

Choose a model per provider in **AI providers**. Leave the CLI model blank to use its default. Review the destination again after switching.

Choose **AI providers → Ollama → Find local models** to list installed models without sending a prompt. The built-in Rust client needs a running local Ollama server.

## Checks

```sh
cargo xtask check
cargo xtask runtime
cargo xtask licenses
```

Run `cargo xtask docs` for just the offline inline link and heading checks included in `cargo xtask check`.

The separate `cargo test -p kitweft-desktop --features window-test --test window` opens a foreground graphical window. Only run it in an available interactive session. The Rust runtime probe checks a POSIX PTY and an installed Codex CLI schema independently of the desktop UI. The native window test also runs two shell tabs and a managed service on Unix. Set `KITWEFT_TEST_CODEX=1` for the optional native Codex connection check.

The large-file editor uses bounded windows for UTF-8 files. Review concurrent edits before saving. Windows, Linux and Intel Mac runtime behavior has not been verified. See [milestone reviews](docs/milestone-reviews.md).

Licensed under [AGPL-3.0](LICENSE). The input control adapts the [GPUI input example](https://github.com/zed-industries/gpui) under [Apache-2.0](docs/licenses/GPUI-APACHE-2.0).
