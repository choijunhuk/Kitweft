# AI connections and usage

On a new project, Home highlights the first detected CLI. If none is found, Home offers local model discovery through Ollama. This does not check sign-in or send any messages. Review the selected provider before confirming. Home and AI providers remember your last available tool selection for this project on this device. The preference stores only the provider name. Reopening a project does not restore a draft, model choice or permission to send. A configured CLI can use its own login, extensions and remote models. Sending a prompt can cost money. Never paste a secret into a prompt or a handoff.

| Connection | Scope | Usage source | Limits |
|---|---|---|---|
| Codex app server | Project conversations, approvals, changes and interruption | Turn token events and account usage windows | 12 turns per history page, 4 MiB per response |
| Claude Code | One request in a temporary folder | Reported tokens, cost and optional limit events | Requires an existing CLI login |
| [Antigravity CLI](https://antigravity.google/docs/cli/headless/) (`agy`) | One streamed request in plan mode with sandbox enabled and slash expansion disabled | Final input and output counts when reported | No cost or quota lookup. Requires an authenticated CLI supporting these flags. |
| Gemini CLI | One request in plan mode | Reported statistics | No account quota lookup |
| OpenCode | One request in plan mode | JSON events when available | Existing provider configuration applies |
| Aider | One request in ask mode | Unknown when the command supplies no usage data | Unix stdin adapter |
| Ollama | One request to the loopback endpoint on port 11434 | Reported evaluation counts | Requires a local server and a model already installed |

**Remember** stores the selected Codex conversation ID in the local project return record. It omits conversation text. If you include that record in a private backup, its ID is included. Use **Workspace return → Read saved Codex conversation** to request history. Kitweft checks up to five pages of unarchived project sessions (50 per page) and verifies the returned directory. For older conversations, use title search. Clear any active draft first. Opening history does not submit a turn or replay approval decisions.

Only Codex has a session browser here. One-shot adapters cannot restore or fork a provider conversation. **AI handoffs** saves a project-scoped note with its source and summary. Copy only the material intended for the next recipient. Choosing a different provider does not send a saved note.

The local usage ledger can recommend a provider by frequency or average reported cost per request for this project this month. A provider with missing costs is excluded from cost-based rankings. The estimate shows this monthly project average and its request count for the suggested provider. It is not a model quote and does not add to recorded spend. Recommendations never send a request. Missing costs and token counts remain unknown. A daily or monthly budget can prevent new requests. It cannot guarantee the final price of an in-flight request. A request that exits with an error can still have reported usage.

**Project activity** links each provider’s outcome and reported usage by local `run:` ID. Codex approvals share that ID. A queued response only confirms that Kitweft queued it. If the completion event never arrives, the result stays unconfirmed. The local ledger records whether a diff was reported, without saving its contents, commands or prompts. Older entries and imported usage summaries have no run link.

## 한국어 요약

**작업 공간 기억**은 선택한 Codex 대화의 ID를 프로젝트별 복귀 파일에 저장합니다. 이 파일을 비공개 백업에 포함하면 ID도 함께 저장됩니다. **작업 복귀 → 저장한 Codex 대화 읽기**를 누르면 현재 프로젝트의 보관되지 않은 대화를 최대 5페이지(페이지당 50개)까지 대조한 후 기록만 읽습니다. 목록에 없으면 제목 검색을 이용하세요. 미전송 초안이 있으면 복귀를 보류하며, 작업이나 승인은 재전송하지 않습니다.

Codex는 작업 폴더별 세션, 승인, 변경 내역과 계정 한도를 연결합니다. Claude Code, Gemini CLI, Antigravity(agy), OpenCode, Aider, Ollama는 단일 요청 방식입니다. Aider는 Unix에서만 사용할 수 있습니다. Ollama에서는 로컬 모델 찾기를 누르거나 설치한 모델 이름을 입력합니다.

**AI handoffs**에는 출처와 요약을 직접 기록합니다. 다른 AI로 넘길 때 복사할 내용을 먼저 확인하세요. 저장한 메모는 자동으로 전송되지 않습니다. 사용량과 비용은 제공자가 보고한 값만 집계합니다. 실패한 요청도 과금될 수 있으며, 일·월 예산은 이미 시작된 요청의 최종 비용을 보장하지 않습니다.

**Project activity**에서 각 AI의 실행 결과와 보고된 사용량을 같은 `run:` ID로 찾을 수 있습니다. Codex 승인 응답도 이 ID에 연결됩니다. 응답을 대기열에 넣은 뒤에도 완료 이벤트가 없으면 결과는 미확인으로 남습니다. 활동 기록에는 변경 보고 여부만 저장합니다. 명령, 프롬프트, 변경 내용은 저장하지 않습니다. 이전 기록과 가져온 사용량 요약에는 실행 ID가 없습니다.

**Search titles** limits the Codex query to the current project. **Load more sessions** appends the next page for the same search without opening or sending anything. Searching titles and loading older turns leave the draft in place. Finish or clear a Codex draft before switching conversations, starting a new chat or confirming a fork. **Fork session** requires confirmation. A successful fork creates a conversation without sending a new turn. Reopen the new session if loading its messages fails. A history page beyond the display budget leaves the visible conversation unchanged.

The Usage panel shows the latest 20 local Codex decisions. It distinguishes explicit approval, refusal, policy denial and interruption. A queued message only records local transport acceptance. The audit table stores numeric categories, a project identifier and time. It never records command text, prompts or file contents.

## Memory boundaries

Project notes are the default. Global notes appear only when selected. Team, person and task notes are local to the current project and the entered scope name. Copying is explicit. A scope name organizes local notes and is not an authenticated identity. Do not store credentials. Common assignments, key headers and token formats are rejected, but the filter cannot recognize every secret.

## Role dependencies

For a user-approved Codex edit in its own managed Git worktree, see [Mission roles and models](mission.md).

Mission control orders assignments by their longest chain of prerequisites. Tasks in the same stage can be independent even when they use the same tool. Select an input to inspect its status and output. Every model request still requires review. A completed answer does not establish that tests, a merge or a deployment succeeded.

## Inline edits

Set the destination under **AI providers** before choosing **AI edit** in a normal editor tab. In selection mode the request contains the selected code and instruction. In insertion mode it includes up to 256 UTF-8 bytes on each side of the cursor. Inspect the outbound text and selected provider. **Confirm send** starts one request and may incur costs. A one-field JSON reply supplies replacement text only. Kitweft does not execute returned commands.

Compare the old and new text. **Apply to buffer** makes an undoable edit without writing to disk. A changed file, selection or draft invalidates the proposal. Reload the current text and prepare a new request after a conflict. Credentials may not be recognized by local filters. Avoid submitting secrets.

## Reviewed references

Use **Draft handoff** on a Codex reply or a response in **AI providers**. Kitweft copies the selected response and its source into an editable project note. It does not add your original prompt or neighboring messages. The answer itself can quote private data. Review it before saving or transferring. For responses over 8 KiB, the draft includes the opening and ending with an explicit omission marker. This is a local excerpt and incurs no model request.

Choose **Discard handoff draft** to clear unsaved note fields or **Save local note** to persist the edited text. **Prepare AI draft** on a saved note creates a new request for review. This does not restore the original provider session, and switching providers still requires a fresh approval.

Choose a scope in **AI handoffs** before searching. A note can become a local draft. Review the text, provider and model before sending. Edits invalidate confirmation. Clear a note draft to remove its link to the original. Failed requests retain the original authorization checks.

A task-scoped note can be attached to a ready final task in **Mission control**. Its result cannot automatically feed a subsequent task. Kitweft checks the note and permissions again before sending. The [harness library](harness-library.md) also allows a selected Skill or agent reference to be attached to a matching role. Saving the role keeps the version reference. Switching versions requires reviewing the updated reference. The combined prompt must fit within 64 KiB.

[Usage and recommendations](usage.md) describes local estimates and unknown provider limits.

## GitHub Actions handoff

Refresh recent checks and deployment history in Remotes. Each run shows its full commit when available. Kitweft links open PR heads and recent deployments by exact commit within the repository. A PR head can differ from the merge commit tested by Actions. No match in the limited history leaves the deployment outcome unknown.

Use **Review CI failure** for a completed failed run. Compare the run and local commits and inspect the log excerpt for private content. **Prepare CI draft** rechecks the account, repository, attempt, commit and excerpt before preparing an editable local draft. Review the provider, model and complete draft separately before sending. Automatic redaction can miss sensitive content.

An issue mission is bound to the worktree selected when the issue was reviewed. Kitweft compares its canonical path, GitHub origin and HEAD before planning and submitting the request. A moved HEAD requires a fresh issue review. Local paths and account names stay outside the generated issue prompt. This check covers the commit and does not certify uncommitted file contents.

## Link an issue task to a commit

1. Review a GitHub issue and prepare a mission. Assign a Codex role to a clean managed worktree. Keep the original mission open.
2. After the role finishes, inspect the changes. In the assigned worktree, stage the reviewed files, optionally run a staged snapshot test and create one commit. Use another window or terminal for this step. Keep the main checkout on the reviewed base.
3. In the completed role, select **Review task commit**. Compare the repository, issue, run ID, branch, full commit and tree. **Confirm local link** saves the association on this device. It never creates a commit, sends an API request, posts to an issue or opens a PR.
4. Refresh GitHub status and delivery history in Remotes. Kitweft compares the saved commit with open PR heads, recent workflow runs and deployments from the same repository. A successful build does not imply deployment. A merge commit, squash commit or later PR head may have a different SHA. Missing entries in these limited snapshots remain unknown.

Only a direct child of the assigned revision can be linked. Saved paths and regular-file bytes must match the worktree observed at task completion. A rename is compared as deletion and addition. Symlinks, submodules or a clean filter that changes file bytes may prevent linking. Matching contents support user attribution but cannot establish who authored a change. A test ID identifies the latest local verified tree result available at link time in the assigned worktree since the run finished. Imported history is excluded. Issue links stay local and are separate from private history exports.

## 이슈 작업과 커밋 연결

검토한 이슈에서 미션을 만들고 Codex 역할에 작업 트리를 할당합니다. 작업 완료 후 다른 창이나 터미널에서 해당 작업 트리의 변경을 검토하고 커밋 한 개를 만드세요. 주 저장소의 기준 커밋은 그대로 유지합니다. 완료된 역할에서 **작업 커밋 검토 → 로컬 연결 확정**을 선택합니다.

GitHub 상태와 배포 이력을 새로 고치면 전체 커밋 해시가 같은 PR·CI·배포 결과를 구분해 표시합니다. 연결은 기기에만 저장됩니다. 테스트 ID는 연결 당시 해당 작업 트리에서 확인된 결과이며 나중에 수행한 테스트를 자동 반영하지 않습니다.

### Ollama from the Rust desktop

In **AI providers → Ollama**, choose **Find local models** to request [the model list](https://docs.ollama.com/api/tags). The list request sends no prompt. The home screen also offers **Find local models**. You can choose the first model while keeping an ordinary unsent draft. To change an assigned model from the picker, clear the draft first. You can also type a model name in AI providers. Changing a reviewed destination requires another review. Kitweft never installs models automatically. Before generation or embedding, Kitweft checks the catalog again, including for typed model names. Missing models, names containing `cloud`, entries marked with remote metadata and conflicting local/remote aliases are rejected before sending the prompt or excerpts. A missing tag means `latest`. Model names are matched case-insensitively and explicit tags retain their case. This check relies on the server reporting accurate metadata.

The Rust client sends requests directly to `127.0.0.1:11434`. It uses no curl executable, proxy or redirect. [Generation](https://docs.ollama.com/api/generate) uses a non-streaming response and records the counts the server supplies. Stop disconnects the local request. It cannot guarantee when the server stops computing. A loopback address alone does not prove that the server runs inference locally. Use a trusted server and check its cloud settings. The list can take up to 15 seconds while the server starts.

### Choose a model for one-shot requests

In **AI providers**, enter a model identifier before reviewing the request. Claude Code, Gemini CLI, Antigravity, [OpenCode](https://opencode.ai/docs/models) and [Aider](https://aider.chat/docs/config/options.html) receive the selected identifier as a separate `--model` argument. Leave the field empty to use the CLI default. OpenCode expects `provider/model`. Ollama requires an installed model.

Each provider keeps its own selection in the current window. A provider change clears the send confirmation while retaining the prompt. Inline edits also compare the destination again before sending. A response marked **Requested model** records what Kitweft asked the CLI to use. CLI routing and the effective model can differ. Only enter model identifiers, never API keys.

## Inspect a failed terminal run

Choose **Preview failed output** on an exited local session. Kitweft checks a
redacted excerpt for common errors. A port conflict links to Processes,
a missing command to Environment, a missing path to Files and a permission
error to Permissions. These links only open the named panels. They do not run
commands, change permissions, stop processes or send logs. Review any editable
AI draft separately. SSH and protected sessions are excluded.

## Review selected Git lines

Open a staged or unstaged hunk and choose **Review lines**. A minus sign identifies the old file's line number and a plus sign identifies the new one. Enter comments beside the lines you want reviewed. **Prepare AI draft** checks the diff again and includes the relative file name, index or working tree, and only the commented changes. An existing AI draft stays intact.

The draft is a snapshot. If the file changes after preparation, regenerate it for current results. Inspect the text and destination before confirming a request. Secret checks are partial. If a diff is stale, use **Copy comments** to keep the signed line numbers and notes on the clipboard before discarding and reopening the hunk. Comments stay in the open editor until discarded and are not saved across restarts.

Review supports existing UTF-8 text hunks up to 2 MiB with up to 200 changed lines. Select up to 20 lines per draft, with 4 KiB per line, 2 KiB per comment and 64 KiB total including JSON encoding.

## Draft commit messages and pull request descriptions

In **Branches & commit**, choose **Review index** and then **Draft commit message** to summarize the entire reviewed index. For a pull request, open the branch list and choose **Draft PR into this branch** beside the intended local base. The comparison covers committed changes from the common ancestor to the current branch tip. Local branches may differ from GitHub. Refresh them first if needed.

Both actions prepare an editable provider prompt containing file paths, addition and deletion counts, and Git object IDs. PR drafts also include local branch names. Renames appear as deletions and additions. Binary counts are unknown. Source bodies and commit messages are excluded. Check the scope and add intent or test evidence before sending. Copy any useful response into the relevant form and review it there. No commit or PR is created by preparing a draft.
