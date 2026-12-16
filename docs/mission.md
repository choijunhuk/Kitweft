# Mission roles and models

A role profile describes the assignment. A task session records the actual provider run. Kitweft stores local role profile metadata and selected model text without storing the task prompt or result in the profile file.

Use **Role provider** on a waiting, ready or interrupted task to cycle between Codex, Claude Code, Gemini CLI, OpenCode, Aider on Unix, and Ollama. Apply or clear a pending model edit first. Changing providers clears the previous model and review. A managed edit assignment stays bound to Codex until you clear it.

For a read-only role, **Suggest alternative** ranks other providers by recent request count in this project. It uses this month's records with activity in the last 14 days. It excludes unavailable CLI paths, observed Codex exhaustion and recent Claude rejections, and applies the recorded daily and monthly spending limits. Ollama still needs a running service and an installed model. No network or account probe is made.

**Choose suggestion** rechecks the recommendation. A changed recommendation needs another choice. Switching clears the model and previous prompt approval. Select a model as needed and review the destination and prompt again. The suggestion never sends a request. Roles with an edit assignment stay bound to Codex.

For OpenCode, use `provider/model` or leave the field blank. Aider runs in ask mode. For Ollama, choose **Find local models** in the role panel. Selecting a listed model sets the role model and clears the previous request approval. Apply or clear any unfinished model edit before selecting. Discovery checks role permissions and sends no task text. The local catalog is checked again before generation. Claude Code and Gemini CLI also accept explicit model identifiers. Blank CLI fields select each CLI's configured default. Check the provider and complete request again before confirming. A role saved with a newly supported provider cannot be loaded by a build that predates that provider.

The mission summary counts attempts that started, including retries, and shows the available cost for completed roles. A leading `≥` marks a partial amount. A missing price is unknown, including for a failed or cancelled attempt. Use **AI usage** for the recorded spending ledger across requests. A previous result retains its original provider and model when you prepare another attempt.

Codex role requests use a fresh thread, read-only by default. With an explicit model, the thread response must report the same identifier before Kitweft submits the prompt. The turn also specifies that identifier. If an alias resolves to another name, use the exact ID or choose the default. Normal chats and resumed sessions keep their own configuration. The selected identifier appears in the request preview and is checked again before launch. Changing it requires a new review. A CLI alias may resolve to a different concrete model after the CLI changes, so the displayed identifier is the requested selection rather than a guarantee of backend identity.

Saved role profiles stay read-only with task-scoped memory. The model setting does not expand tool permissions, project scope, or the allowance to transfer package text. Reusing a stored package or note requires a fresh prompt review and the existing policy checks.

## Editing in a managed worktree

1. In **Mission control**, create a mission and select a Codex role. From the main checkout, open **Worktrees**. Create a branch worktree or refresh the list. Git checkout may run hooks.
2. Choose **Assign to Codex role** on a clean Kitweft-managed worktree without ignored files. Review the path, branch and commit. A role may occupy one worktree at a time. Assignment alone sends no request. **Return to read-only** clears an idle assignment and keeps its files.
3. Choose **Review request** and inspect all text and handoffs before **Confirm send**. A subscription or API may be charged. Kitweft checks the project and worktree policies, ownership, branch, both HEADs and cleanliness again before dispatch. The thread must confirm workspace writes with network and temporary-directory access disabled. A missing confirmation stops the turn.
4. The workspace home lists roles awaiting approval. **Review role approval** checks the current request identity and opens the matching role. A pending model draft must be applied or reverted before switching roles. Opening the role never approves the request. Watch for approval requests in the task detail. Review the command, directory and reason. **Allow once** may let a command run outside the sandbox. Decline any request that exceeds the intended scope. A worktree shares Git metadata with the main checkout and does not isolate processes or ports.
5. Compare the reported diff with the Git paths detected at completion. Overlapping paths are flagged across completed assignments. Inspect and test changes before committing. Kitweft never commits, merges or removes a worktree automatically when an agent finishes.

Kitweft holds a branch lock for the active task or a managed worktree service. A durable marker blocks reuse and removal if the edit outcome is unknown. After a disconnect or cancellation, inspect local changes and verify the task stopped, then use **Worktrees → Refresh → Review pending edit → Confirm task stopped**. This clears only the reviewed marker. It does not kill a process, repeat the request or discard files.

## 역할별 편집 작업

**미션 컨트롤**에서 Codex 역할을 선택한 뒤 주 저장소의 작업 트리 목록에서 깨끗한 관리 대상에 **Codex 역할에 할당**을 누릅니다. 경로와 브랜치, 기준 커밋과 전송 내용을 검토하고 요청을 확정해야 실행됩니다. 역할 프로필에는 쓰기 권한이 저장되지 않습니다. 동시에 수정할 역할마다 별도 작업 트리를 배정하세요.

명령 승인 시 샌드박스 밖에서 실행될 수 있습니다. 변경은 Git에서 별도로 확인하세요. 연결이 끊기거나 취소한 뒤에는 실제 작업이 멈췄는지와 남은 파일을 먼저 확인하고 **미확인 편집 검토 → 작업 종료 확인**을 선택합니다. 명령을 재실행하거나 작업 파일을 삭제하지 않습니다.

## Combine results from several roles

Choose **Add role**. While the form is open, select the role cards on the left whose results the new task needs. Select a card again to remove it. Check the numbered input list before choosing **Add after inputs**. With no inputs, **Independent** creates a task that can start separately.

All selected tasks must finish successfully before the request can be reviewed. A task with a private task note cannot supply results. Each selected result is quoted as JSON with its task number and role. Check the content and destination before confirming a send, especially when switching providers. Creating the role sends nothing. Changing any selected result invalidates the reviewed request.

## Find work that needs attention

Use **Next approval**, **Failed or cancelled** or **Next ready task** to cycle through matching roles. These controls only select a role. They never approve a request, retry a failed task or send a prompt. The blocked count covers downstream tasks whose inputs failed or were cancelled. Follow the numbered input links to inspect the cause.
