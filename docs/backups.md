# Local backups

Choose the settings categories to back up. To include a private file, enter a path and select Include private file. Empty or invalid paths do not affect ordinary settings backups until selected. For a private file, enter a path under `memory/`, `workflows/` or `return/` ending in `.json`. Examples are `memory/global.json`, `workflows/build.json`, and the project-specific return record shown in the workspace settings. Only existing valid JSON files are included. A possible credential blocks backup creation.

Private snapshots stay on this device and are excluded from folder exchange. Shareable snapshots include only approved settings categories. Preview a single file from a snapshot before restoring it. Group and bookmark previews show additions, removals and changed values in pages of 12. Choose **Keep local settings** to close the comparison or **Restore this file** to replace just that file. Private contents stay hidden. Restoration checks that the current file still matches the preview, saves the previous bytes separately, and leaves all other files untouched. Use the private history controls to export usage, approval decisions, AI outcomes, Git test results and workflow transitions from a consistent SQLite read transaction into a new JSON archive. Review its project, record counts and path before additive restore. The importer checks the exact archive bytes again, preserves existing rows and budgets, and tracks each row’s original database and row ID so same-device restore, overlapping exports, and relayed exports add only new rows. Conflicting data for an existing origin and row ID is refused. Historical queued flags are audit records and do not restart work. This archive excludes budget settings, execution state, raw prompts and secrets. Keep the JSON archive private.

## Incremental activity backups

Choose **Export private history** with an absolute path to a new JSON file. This creates a full version 3 backup of the selected project. To export changes, select that file under **Review history archive**, choose **Use as backup base**, then enter a new destination and export. **Clear backup base** returns to full exports.

Each incremental file includes changes since the selected full backup and the parent records needed to link them. Keep the full backup and the latest incremental file together. To restore a point in time into an empty ledger, review and restore the full file first, followed by the desired increment. Restore into a populated ledger is additive. It preserves newer results and rejects conflicting records in a single transaction. No command, approval or agent session is replayed.

The baseline must be a full version 2 or 3 file from the same ledger and project. Version 1 usage and approval files remain readable. Import keeps original row identities, remaps local links, and marks imported events in the timeline. History files are limited to 8 MiB and 100,000 rows per category. Protect them as private files. Imported costs contribute to local usage totals.

**증분 이력 백업**은 전체 백업을 먼저 만든 뒤 **기록 아카이브 검토 → 기준 백업으로 선택**을 누르고 새 파일 경로로 내보냅니다. 같은 프로젝트와 DB에서 만든 버전 2 또는 3 전체 백업만 기준으로 사용할 수 있습니다. 빈 DB에 복원할 때는 전체 백업을 먼저 가져오고 원하는 시점의 증분 파일을 추가하세요. 기존 DB에서는 원본을 지우지 않고 기록을 합칩니다. 가져온 승인이나 명령은 실행되지 않습니다.

## WebDAV and self-hosted HTTPS storage

1. Choose **Back up for sharing**. Only group labels and the workspace bookmark can be shared. Both may expose local paths. Ordinary and private snapshots stay local. Older files without an explicit sharing marker must be recreated.
2. In **Backups**, switch to **Git / WebDAV**. Enter an existing HTTPS collection followed by the exact snapshot filename, for example `https://storage.example/kitweft/b1234567890-42-1.json`. Use ASCII hostnames, an optional port and simple path segments. Credentials, query strings, fragments and redirects are rejected.
3. Optional bearer authentication uses the current project's `KITWEFT_WEBDAV_TOKEN` reference in **Secrets**. Store it with the existing vault CLI. Select **Use saved authentication** only for the intended server. The token goes to that endpoint on each request, including the initial check. Use a narrowly scoped token.
4. Choose **Review upload** or **Review download**. Review the destination, direction and token choice, then select **Confirm transfer**. Review itself makes no network request. A changed destination, authentication choice or upload snapshot invalidates confirmation.
5. Downloads enter the imported cache. Preview each file before restoring it. Existing settings and snapshots with conflicting contents are never automatically replaced locally.

The server needs GET and conditional PUT with `If-None-Match: *`. An upload checks for an existing object, sends only a missing snapshot and reads it back to compare bytes. A server must honor the condition to prevent concurrent overwrites. A PUT response of 200 or 204 leaves creation unconfirmed. Check the remote file before retrying. There is no automatic retry. Checksums detect corruption. Use a trusted server because snapshots have no publisher signature.

Rust invokes the system curl at `/usr/bin/curl` or Windows `System32\curl.exe` without inherited proxy variables or curl configuration. A missing client, a required proxy or unavailable certificate validation can prevent transfer. Local backups remain available.

## WebDAV 사용법

**공유용 백업**으로 만든 백업의 파일 이름을 HTTPS 폴더 주소 뒤에 붙이세요. 그룹과 작업 공간 북마크에는 로컬 경로가 포함될 수 있습니다. 비공개 메모나 프로젝트 설정은 전송하지 않습니다.

전용 토큰이 필요한 경우 프로젝트의 비밀 저장소에 `KITWEFT_WEBDAV_TOKEN`을 등록하고 **저장된 인증 사용**을 선택합니다. **업로드 검토** 또는 **다운로드 검토**에서 대상 서버를 확인한 뒤 **전송 확정**을 누르세요. 다운로드는 가져온 백업에만 저장됩니다. 복원하려면 파일별로 검토하세요. 서버가 조건부 생성을 지원해야 하며, 결과가 불분명하면 재시도 전에 원격 파일을 확인하세요.

## Git snapshot exchange

Use a dedicated trusted Git repository. Choose **Back up for sharing**, then **Git / WebDAV**. Enter `git+https://github.com/OWNER/REPOSITORY.git#SNAPSHOT-ID` using the exact ID shown in Backups, without the JSON extension. Select **Use saved authentication** for an existing GitHub CLI login on github.com. Other Git HTTPS hosts support anonymous access only. Git never receives the WebDAV vault token.

Choose **Review upload** or **Review download**, check the URL and authentication choice, and select **Confirm transfer**. An upload creates a branch named `kitweft-backups/SNAPSHOT-ID` containing a single parentless commit with one file, `snapshot.json`. Branch creation can trigger server-side CI. Check repository visibility and automation before confirming. Each upload uses a temporary bare repository. The project index, current branch and remote settings are untouched. Existing matching data is reused. A different snapshot at that ID stops the transfer.

A download fetches a single branch at depth one, checks the commit and tree, and imports the validated file into the local backup list. Git transfers can consume disk space before the file size check, so only use repositories you trust. SHA-256 format repositories are currently unsupported. No transfer is scheduled automatically.

## Git 백업 교환

공유용 백업을 만든 뒤 **Git / WebDAV**에서 `git+https://github.com/소유자/저장소.git#백업ID` 형식으로 입력하세요. ID에는 확장자를 붙이지 않습니다. **저장된 인증 사용**은 GitHub CLI에 로그인된 계정을 사용합니다. 다른 Git HTTPS 호스트는 익명 접근만 지원합니다.

업로드는 전용 브랜치에 파일 한 개를 담은 커밋을 생성합니다. 브랜치 생성 시 CI가 동작할 수 있으므로 전송 확정 전에 저장소 공개 범위와 자동화를 확인하세요. 다운로드는 백업 목록에만 추가하며 복원은 별도 검토가 필요합니다.

Version 3 adds a partial-cost marker to usage records. Restoring older files preserves any existing partial-cost marker for the same record. Older readers that support only versions 1 and 2 cannot open new archives.

이력 백업 버전 3은 일부 비용만 확인된 요청을 구분합니다. 기존 버전 1·2를 읽을 수 있으며, 이전 백업을 다시 가져와도 이미 기록한 부분 비용 표시는 사라지지 않습니다.

## Local indexes and workspace saves

The project list derives direct child counts from the saved parent links.
Kitweft indexes those links by project and workspace in
`project-relations.sqlite`. Restoring the original settings and refreshing
the project list rebuilds the index. The links never confer permissions.

**Remember** saves the current return summary and records counts in
`return/history.sqlite`. **Workspace return** displays the ten most recent
saves in UTC. A dash means the count was unknown. Zero means none. The
history keeps up to 100 entries per project without command text, paths,
conversation identifiers or tool names. It cannot replay an earlier session.

A valid legacy summary contributes its counts on the next save. If the
history database is unavailable, Kitweft can still save a valid current
summary and displays a warning. An invalid or foreign current summary is
preserved for inspection. The two local SQLite files are separate from the
portable settings snapshots and usage-ledger backups.
