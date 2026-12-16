# Workspace permissions

Open **Permissions** and select **Reload permissions** to inspect the current project. Block or unblock a category, then confirm the change. Unblocking restores the ordinary action checks. It does not approve a command or send any data.

The rules apply to Kitweft entry points. They are not a sandbox. A process already running can still use the access granted by the operating system. Stopping a process, interrupting a turn or declining an approval remains possible after a rule changes.

| Category | Entry points |
| --- | --- |
| Editor file reads and search | Opening documents, paging large files, searching content or symbols, updating and querying the project index, preparing semantic search |
| Editor saves and replacements | Saving either editor, applying reviewed replacements and writing large-file chunks |
| Terminals and services | Shell launches and input, including broadcasts, profile and supervisor launches, isolated tests and Worktree services |
| Workflows | New workflow steps and rollback commands, including the CLI and triggered workflows |
| AI requests | Codex connection and new requests, one-shot providers and mission requests |
| Codex workspace edits | New edit turns and allow-once responses |
| Secret injection | Secret-backed service launch before resolving secret values |
| External tools | Registered or built-in extension execution |
| Language server | Starting rust-analyzer for saved Rust source |
| Debug adapter | Starting a local debug adapter |
| Remote access | Git remote connections and GitHub CLI requests |
| Remote changes | Push, issue and PR creation, review comments, merge and Actions control |

Each rule file is local to the user under `~/.kitweft/policies`. Its canonical root must match the selected project. Linked worktrees also respect a block in a recognized main checkout. Moving a folder changes its identity. Confirm restrictions at the new location before launching any task. An unreadable or invalid rule file blocks the affected check. Reload after another window edits restrictions.

## 한국어 요약

**권한**에서 현재 설정을 불러온 뒤 차단하거나 해제할 항목을 확인합니다. 작업을 시작하거나 다음 단계를 실행할 때 다시 검사합니다. 이미 실행된 외부 프로세스의 운영체제 권한까지 회수할 수는 없습니다. 중단과 거절은 계속 가능합니다. 연결된 Worktree는 확인된 원본 저장소의 차단도 따릅니다. 폴더를 옮기면 새 경로의 설정을 확인하세요.

## Actor-specific restrictions

Use the actor selector to restrict a user, mission roles, extensions or automation. An Everyone block applies to every actor. Linked worktrees inherit recognized main-workspace restrictions. The available actions reflect the entry points for that actor. Saved mission profiles remain read-only. An explicit Codex delegation can edit a managed worktree for one task.

**Local handoff notes** controls access to the note store. **Outbound data handoff** is checked at supported transfer points, including mission prompts, AI provider requests, external workflow effects, IDE publishing and extensions. A general shell or a tool with OS access can still use its own network connection. Blocking one Kitweft action cannot retract data that has already been sent.

## Restrict delegated edits

Choose **Mission roles → Delegated worktree edits** and confirm **Block** to keep roles advisory while leaving direct user edits subject to their existing permissions. The same restriction under **Everyone** also applies to delegated assignments. Permission changes affect new requests and approval decisions. A block does not stop a running process.

Kitweft checks both the main checkout and assigned worktree when assigning, reviewing, sending and accepting a one-time edit approval. Removing the delegation block never overrides a block on AI requests, transfers or user workspace edits. The permissions panel shows inherited restrictions separately. Reload it after changing a rule in another window.

**미션 역할 → 역할에 위임한 작업 트리 편집**을 차단하면 역할의 자문과 사용자 직접 편집을 유지하면서 편집 위임만 막을 수 있습니다. 기본 작업 트리에서 설정한 제한은 연결된 작업 트리에서도 적용합니다. 다른 창에서 바꾼 권한은 다시 읽기로 확인하세요.


## Changing permissions with an open terminal

Kitweft checks terminal permissions when accepting input and again before writing queued commands to the PTY. An observed denial discards pending input. If a prefix has already reached the terminal, reopen the shell before entering another line. Interrupt and stop remain available for local shells. SSH input also requires remote shell and transfer permissions.

A policy change cannot retract bytes already written or undo a command that is running. Check each target after an interrupted broadcast. Kitweft never retries discarded input automatically.

## Changing editor permissions

Block **Editor saves and replacements** to keep reading and editing drafts without changing files on disk. Saving requires both read and write permission because Kitweft checks for changes on disk before replacing the original. A refused save leaves the current draft open. Restore the permission and save explicitly when ready.

Blocking **Editor file reads and search** does not erase text already loaded in a tab or delete an existing index. It prevents new document reads and index lookups through these controls. File names may still be visible. Git commands, other processes and external applications have separate permissions.
