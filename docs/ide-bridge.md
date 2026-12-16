# Local IDE bridge

Kitweft exchanges file locations, selections, and diagnostics through an existing folder chosen by the user. The folder must be outside the project. Nothing is sent over a network. Kitweft never starts an IDE from bridge data.

Kitweft writes `kitweft-<project-id>.json`. An external IDE integration may write `external-<project-id>.json` in the same folder. Each side reads the other file only when the user asks. The project identifier is derived from the canonical local project path. A bridge file for another project is rejected.

Each JSON object uses version 1 and contains `project`, `relative`, `line`, `column`, `end_line`, `end_column`, and `diagnostics`. A diagnostic contains `line`, `column`, `severity`, and `message`. Lines and UTF-16 columns start at one, and the selection end is exclusive. Equal start and end positions represent a cursor. Severity is `error`, `warning`, `info`, or `hint`. Diagnostic messages may contain newlines and tabs. The project-relative file must exist within the project. A snapshot holds at most 64 diagnostics and 128 KiB of JSON. No file content, executable action, credential, or AI prompt belongs in this format.

The bridge provides a local data protocol. External IDE adapters must implement their own explicit user-controlled read and write action. The current Kitweft pane displays incoming locations and diagnostics for review. Opening the file in an editor requires a separate action and a fresh validation of the external snapshot.

## Project preferences

In **IDE bridge**, select the external editor and the shell for new local tabs. Choices are saved outside the workspace, scoped to its canonical path. Selecting a program does not launch or install it. Another window's changes require a fresh review.

Choose **sh**, **bash** or **zsh** on Unix, or **cmd** or **PowerShell** on Windows. Unix and Windows keep separate choices. Bash skips profile and rc files, zsh starts with `-f`, and Windows PowerShell uses `-NoProfile`. These choices apply only to new interactive local tabs. Services, SSH, persistent tmux sessions and existing tabs retain their own launch settings.

## External editor

Choose VS Code, VSCodium or Cursor. Prepare a saved selection in Kitweft and choose **Review editor location**. Inspect the executable and position before confirming **Open in selected editor**. Kitweft uses the [VS Code CLI](https://code.visualstudio.com/docs/configure/command-line) convention `--goto` for the starting cursor only. The installed editor must support that argument. Confirm the result in the destination editor. The exchange file carries the full range. Outgoing diagnostics default to off for each prepared selection. Review messages before opting in, since they can quote source text. Use a private folder outside cloud sync.

For the return trip, add this entry to the tasks array in a trusted workspace. Replace both absolute paths. Save the document and run the task at the cursor. It invokes the Rust executable directly using [task variables](https://code.visualstudio.com/docs/reference/variables-reference).

```json
{
  "label": "Send cursor to Kitweft",
  "type": "process",
  "command": "/absolute/path/to/kitweft-desktop",
  "args": ["--ide-send", "${workspaceFolder}", "/absolute/private/exchange", "${file}", "${lineNumber}", "${columnNumber}"],
  "problemMatcher": []
}
```

Choose that same existing exchange folder in Kitweft and receive the position. Review it before opening. Other adapters can append an end line and end column to send a selection. The command checks the saved UTF-8 file up to 2 MiB and rejects positions inside surrogate pairs. Unsaved edits in the external editor are invisible to Kitweft.
