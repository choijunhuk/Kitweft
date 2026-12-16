# Headless service supervisor

`kitweft-supervise --root PROJECT --command-stdin --run` starts one explicitly requested foreground service after reading a bounded single command line from standard input. Desktop launchers should use this form so the command is absent from process arguments. The older `--command` form remains available for CLI compatibility. Existing `--restarts 0..3` and `--idle-seconds 1..3600` options remain available. The process keeps a per-project and per-command lock. It writes a private local record containing a run ID, PID and timestamps. It does not persist the command text, project files or output.

Use `--status` with the same root and command to read the current run ID, PID, start time, heartbeat time, lock state and whether the heartbeat is fresh. A held lock plus a fresh heartbeat is evidence that the original supervisor still owns the run. A PID alone is never treated as ownership. Manual supervisor runs never register a login item. Login startup requires a separate user confirmation.

Use `--stop --identity ID` with the same root and command to request cooperative shutdown. The running supervisor reads the matching request and stops its own child. The status and stop commands never signal a PID from the record. A stale ID or unlocked record cannot stop a later run. The command line still contains the foreground command while invoked, so avoid putting secrets in command arguments.

Records live under the current user's `.kitweft/supervisor` directory and can be inspected after the desktop app exits. If the supervisor exits, it removes its own record. An abrupt crash may leave an unlocked stale record, which status reports as not running. No cross-machine service control or daemon installation is provided.

Headless tests use isolated temporary project folders. They do not change login jobs or system settings.

In **Service profiles**, review the saved project, command and optional port. Choose zero to three restarts and an optional inactivity cutoff. **Trust & start in background** uses the adjacent supervisor binary and discards service output. A quiet process can still be busy. The default disables the inactivity cutoff. To inspect a previous run, review the same profile and choose **Check supervisor**. **Request stop** asks the matching supervisor to stop. Refresh its status to confirm the result.

The Unix integration test uses two separate test processes, an isolated home and a short-lived local command. The second process checks the recorded identity, refuses a duplicate launch and a stale stop, then requests shutdown. This test never starts the graphical app.

## Find background services after reopening Kitweft

The workspace checks local supervisor records on startup. Opening **Workspace return**
or choosing **Reload summary** updates the snapshot. A responding supervisor holds
the run lock and reported a heartbeat within five seconds of the check. The child
service might still be starting. An unlocked record describes an earlier run.

For one matching profile, **Review background service** rechecks the run ID,
lock and heartbeat before opening the existing service controls. No service
is started or stopped by the review. If several profiles use the same command,
choose one in **Service profiles** and check its supervisor. Unmatched records
stay visible without a control button. An ordinary terminal's exited shell
cannot be reattached or replayed through these controls.

## Start a service at user login

In **Service profiles**, review a saved local profile, choose its restart and idle limits, then select **Review login startup**. Check the command, working directory, port and supervisor location. **Enable at login** registers only that profile for future logins. It does not start the service immediately. The setting is off by default and does not run before a user signs in. No administrator or machine-wide service is installed.

Only enable projects whose code and dependencies you trust. The supervisor checks the saved profile SHA-256, project path, shell and automation policy, free port and service lock. It checks the login entry and profile again before retries. The hash covers the profile file, not scripts or binaries the command may invoke. Login jobs use the OS login environment, which may have a different PATH. Output is discarded and vault bindings are not injected. Use an absolute executable path if needed.

To disable, review the profile again and select **Remove login entry**. If the profile was deleted, enter its name and choose **Review removal by name**. Review the previous installation path before confirming. Changed or unrelated entries are left untouched. Removing the login entry does not stop a live process. Use **Check supervisor** and **Request stop** separately.

- On macOS a [per-user LaunchAgent](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html) uses the adjacent supervisor executable.
- On Linux a graphical session supporting [XDG autostart](https://specifications.freedesktop.org/autostart-spec/latest/) is required. Paths with desktop entry substitution or shell metacharacters are refused.
- On Windows a [current-user Run value](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys) is used. Long command lines are rejected. Kitweft serializes its own changes and checks the value before and after writing. A concurrent edit by another registry client is not atomic with this operation.

## 로그인 시 서비스 시작

서비스 프로필을 검토하고 재시작 횟수와 유휴 종료 시간을 정한 다음 **로그인 시 시작 검토**를 선택합니다. 명령과 작업 폴더, 포트, 등록 위치를 확인하고 **로그인 시 시작 등록**을 눌러야 적용됩니다. 기본값은 꺼짐이며 로그인 전에 실행하지 않습니다. 저장한 프로필의 변경은 감지하지만 명령이 불러오는 프로젝트 코드까지 고정하지는 않습니다.

해제하려면 같은 프로필에서 **로그인 시작 해제**를 선택하세요. 프로필을 지웠다면 이름을 입력한 후 **이름으로 로그인 시작 해제 검토**를 선택합니다. 이미 실행 중인 서비스는 별도로 종료합니다.
