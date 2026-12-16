# Editor syntax highlighting

Kitweft colors supported source files with its built-in tokenizer. The optional **Trust & run Tree-sitter** command runs the locally installed `tree-sitter highlight` CLI on the currently saved, trusted file. It never installs the CLI or downloads grammars. Install and configure Tree-sitter grammars separately if you want this feature. The CLI uses the user's existing Tree-sitter parser directories and configuration.

The command is explicit because local grammars can contain executable parser code. Kitweft accepts at most 2 MiB of saved UTF-8 source, caps CLI output at 10 MiB, stops it after 10 seconds, and applies colors only when the ANSI output decodes to the exact saved source. An absent CLI, missing grammar, malformed output, or a file changed during analysis leaves the built-in colors available. Editing the file clears Tree-sitter colors until the user runs the command again. No AI provider or remote service is called.

Kitweft checks the workspace external-tool policy before startup and resolves the CLI outside the project. To verify a trusted installation with a configured Rust grammar, run `cargo test --locked -p kitweft-core --lib installed_tree_sitter_rust_highlights_utf8_and_exact_endings -- --ignored`. The test uses temporary Rust files with Korean text, an emoji, spaces in the filename and four line endings. For grammar setup, see the [Tree-sitter highlight guide](https://tree-sitter.github.io/tree-sitter/cli/highlight.html).

## Dock a tool

Choose Mission control, Workflows, Processes, AI usage, AI handoffs, Workspace return or AI providers and press **Dock beside editor**. The panel keeps the current session and its draft. **Expand panel** opens the full view. **Unpin panel** frees the editor area without resetting the tool. Below 1,220 logical pixels the explorer hides while docked. Below 900 logical pixels only the panel controls remain.

Open Commands to save a window preset. Presets remember the tool, dock, explorer and window bounds. Reopening a preset creates a separate window without copying drafts, replaying commands or starting AI requests.

## Launcher shortcuts

Use the desktop executable as an OS shortcut target. Choose one flag followed by an optional project folder. For example, `kitweft-desktop --search "/work/My project"` opens project search without requiring an open document. On macOS the bundled executable is `Kitweft.app/Contents/MacOS/Kitweft`. On Windows use `Kitweft.exe`.

| Flag | Opens |
| --- | --- |
| `--launcher` | Command palette |
| `--projects` | Project list |
| `--search` | Search field |
| `--ai` | Mission planning |
| `--services` | Service controls |

With no path, Kitweft uses the last remembered workspace when available. For a filename beginning with a dash use `--` before the name. Launching a panel never submits a prompt or executes a service command. No system keyboard shortcut is registered automatically.

## Returning to external tools

Choose **Remember** with a tool selected. **Workspace return → Review saved tool** looks for one matching registration and executable. The saved number is a selection hint. The app restores neither input nor permission. Changed or missing tools require manual selection. Review a fresh preview before launching.

## Debug a local program

In **Debug**, enter the absolute path of a trusted LLDB debug adapter, a project executable built with debug symbols, the source path and a one-based breakpoint line. Select **Review launch**, then **Confirm launch** after checking the paths. This runs local code with the user's privileges. No process attachment, expression evaluation or adapter-initiated terminal launch is supported.

A pending control or stack request gets a delay notice after five seconds.
Kitweft names the pending request and does not resend it. If the adapter
reports a running target without output for 15 seconds, the panel offers
**Pause** for inspection. A quiet target can be healthy. Neither notice
automatically stops a program. **Stop** requests disconnection and target
termination. If the adapter stops responding, check the target separately.

At a stop, **Open stopped source** navigates to the start of the line only when the top stack frame refers to the reviewed project source. The source must fit the 2 MiB editor navigation limit and still match the reviewed bytes. A frame from another file or a changed editor tab cannot redirect the cursor. Continue, pause and stepping require the corresponding thread state. Stop requests a disconnect with target termination. Check the target separately if the adapter disconnects unexpectedly.

The client correlates [Debug Adapter Protocol](https://microsoft.github.io/debug-adapter-protocol/specification) responses by request number and command. To exercise the adapter against a disposable Rust program, set `KITWEFT_TEST_LLDB_DAP` to its absolute path and run `cargo test --locked -p kitweft-core --lib installed_adapter_controls_a_local_rust_fixture -- --ignored`. Native window testing uses the same variable in an isolated test home.

**디버그**에서 신뢰하는 LLDB 어댑터의 절대 경로와 프로젝트 실행 파일, 소스 파일, 중단점 줄을 검토하고 실행을 확정합니다. **정지한 소스 열기**는 현재 최상단 프레임과 검토한 소스가 일치할 때만 해당 줄로 이동합니다. 디버거가 예기치 않게 끊겼다면 대상 프로세스가 종료됐는지 별도로 확인하세요.
