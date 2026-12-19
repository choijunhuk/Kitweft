# External tools

Kitweft checks for local programs when the Extensions panel opens or you choose **Refresh**. Discovery reads executable paths and never starts a tool.

| Tool | Action shown after selection |
| --- | --- |
| VS Code | Open the workspace in a new window using `--new-window`. [VS Code CLI guide](https://code.visualstudio.com/docs/configure/command-line) |
| Godot | Open a workspace containing `project.godot` with `--editor --path`. [Godot CLI guide](https://docs.godotengine.org/en/stable/tutorials/editor/command_line_tutorial.html) |
| Blender | Open an existing `.blend` file selected inside the workspace. [Blender manual](https://docs.blender.org/manual/en/latest/advanced/command_line/arguments.html) |
| Unity Editor | Check the project's `ProjectSettings/ProjectVersion.txt` and require a matching Hub editor and an unlocked project before opening with [`-projectPath`](https://docs.unity.com/en-us/engine/6000.0/manual/unity-editor/command-line-arguments/editor). |
| Docker CLI | Inspect the [local CLI version](https://docs.docker.com/reference/cli/docker/version/) or a filtered command list from `--help`. |
| Docker Compose | Check [`version --short`](https://docs.docker.com/reference/cli/docker/compose/version/) or `--help` using a discovered `docker-compose` executable. |
| Figma | Review a file or design link before handing it to the system. [Figma desktop link settings](https://help.figma.com/hc/en-us/articles/360039824334-Open-links-in-the-desktop-app) determine whether the browser or app opens. |
| Craft Anything | Preview `doctor` or check the installed version and tool counts with `--clean-room capabilities`. Its `rebuild` workflow asks questions in a terminal, so the Extensions panel does not start an unattended rebuild. [Craft Anything README](https://github.com/storytold/craft-anything/blob/main/README.md) |

Choose a tool, enter a file path when needed, and select **Preview action**. Kitweft shows the executable and each argument. **Launch now** rechecks registration, resolved path, file size, modification time and arguments before starting the action. Unix also checks the device and inode. This check cannot authenticate a publisher or protect against changes after the final check. External tools can open windows or operate on the selected project after the user launches them.

## Check tool availability

Unity discovery checks default Hub directories on macOS, Windows and Linux.
If a project is locked, its editor version is absent or the installation uses
another location, the built-in action is unavailable. Close any active editor
before retrying. Opening a Unity project can run its code and import assets.

Docker inspections use a fresh temporary working directory and
[`DOCKER_CONFIG`](https://docs.docker.com/reference/cli/docker/) with a
cleared environment. No daemon operation or container startup is requested.
These checks are not an OS sandbox. Only recognized command names or the
version are displayed. A listed command does not prove daemon availability.
A plugin-only Compose installation may not provide a standalone executable.

In **Figma file URL**, paste an HTTPS file or design link. The preview keeps
the file key and an optional numeric node ID, dropping the title, fragment
and other query parameters. **Open reviewed Figma link** requires an unchanged
input and current transfer and external-tool permissions. The local receipt
records a handoff, not the URL, file contents or proof of successful opening.
This action does not edit the file or call Figma's API.

## Register a tool

Enter a display name, an absolute path to an executable outside the current workspace, and a JSON array of literal arguments. `{project}` is replaced with the canonical workspace path and `{input}` with the text entered for that action. Example arguments follow.

```json
["--new-window", "{project}"]
```

Registration writes `~/.kitweft/extensions.json`. You can remove a custom registration from the panel. The settings file contains only the program path, argument template and display name. It does not contain project contents or credentials. Kitweft does not pass the arguments through a shell. A program may still interpret its own arguments and use its existing account settings, so inspect the preview before launch.

The panel offers a separate capability check for Craft Anything. Craft Anything's MCP server, interactive rebuild workflow and other external apps need dedicated controls and separate verification before they can be managed inside Kitweft.

## Draft an adapter from documentation

1. In Extensions, enter a display name and the absolute path to a trusted direct executable outside the workspace. Open **Draft an adapter from documentation**.
2. Supply the public HTTPS documentation URL, the desired action and up to 32 example lines copied from that documentation. Check the source yourself. Kitweft does not fetch or authenticate the site.
3. Choose **Prepare adapter request**, select a provider and check the entire prompt before sending. The prompt includes the URL, examples, task and formatting instructions. Kitweft does not append your local executable path or display name. Keep secrets and private paths out of all three fields. Your chosen provider may have its own workspace access and charges.
4. For a matching response, choose **Review adapter proposal**. Check the selected example, executable and literal argument list. Supply a new absolute filename ending in `.kitweft.json` under **Adapter manifest** and choose **Save adapter draft**.
5. Use **Preview import** to review registration separately. The generated manifest is unsigned. A configured publisher trust file requires signing through the normal authoring process. Importing does not run the executable.

Use one command per line with the exact executable filename, for example
`demo-tool open FILE`. The model must return an example verbatim and its
arguments in order. `FILE` and `<file>` become `{input}`, while `DIRECTORY`
and `<directory>` become `{project}`. Other arguments may contain ASCII
letters, digits, hyphens, underscores and periods. Quoting, shell pipelines,
new flags and arbitrary code are unsupported. Tool-specific options may
still have side effects. Recheck the selected tool and its arguments before
launch. Safety checks validate the declaration without executing it.

## Local catalog

Enter an existing absolute folder containing adapter JSON manifests, then search by name, publisher or version. Search is local and reads at most 128 entries. Readable entries are listed without checking signatures. Invalid manifests are skipped, so open a specific file with Preview import to inspect its error. Select **Review catalog item** to inspect the executable, arguments, publisher, version and any command change. **Confirm import or update** uses the same checked registration path as a single manifest. It rechecks the selected manifest, executable and settings before writing. Browsing and importing never launch a tool.

## GitHub extension catalog

Configure the local `extension-signers` file described below. Enter a trusted
`owner/repository` and choose **Search GitHub catalog**. The signed-in GitHub CLI
reads `kitweft-catalog.json` from the repository's default branch after the
workspace network policy check. The search text stays local. No repository
is selected automatically.

The catalog is a JSON object with `schema` set to `1` and an `entries` array of
up to 64 objects. Keep the response below 512 KiB. Each entry contains two
strings, `manifest` (exact UTF-8 adapter JSON including any trailing newline)
and `signature` (its detached OpenSSH signature). Set `unsigned` to `false`
before signing. Use JSON string escaping to preserve the original bytes.

Kitweft checks signatures on matching entries before resolving executable
paths. An untrusted matching signature stops the search. Only valid adapters
with an available local executable appear. Review the repository, publisher,
version and arguments before confirming. Import uses the reviewed snapshot
and verifies it again. Search again to check for newer versions. This flow
downloads declarations and signatures only. It never installs executables.


## Signed imports

Kitweft supports detached OpenSSH signatures for schema 1 manifests. The publisher sets `"unsigned": false` and signs the final JSON bytes with the namespace `kitweft-extension-v1`. For `adapter.json`, keep the resulting signature beside it as `adapter.json.sig`. Reformatting changes the signed bytes.

```sh
ssh-keygen -Y sign -f /path/to/publisher-key -n kitweft-extension-v1 adapter.json
```

The recipient independently verifies the publisher's public key and adds its public line to `~/.kitweft/extension-signers` in OpenSSH allowed-signers format. Use the manifest publisher as the principal, for example `test-author namespaces="kitweft-extension-v1" ssh-ed25519 PUBLIC_KEY_BASE64`. Never share the private key. The trust file applies to all manifest imports for this local user. While present, it disables unsigned manifest imports. Manual registrations are separate.

Kitweft requires a system OpenSSH verifier for signed imports. It checks the exact manifest at preview and confirmation. A missing verifier, untrusted identity, invalid signature or changed trust data blocks the import. The verification covers the declaration only. Review the local program separately. Saved tool registrations and re-exported manifests do not carry the publisher signature.

## Record a demonstration

Select **Start recording** before launching a built-in tool from External tools. Kitweft records only the category of each successful request for VS Code, Godot, Blender, Craft Anything, Unity Editor or Docker CLI and Compose version checks. Figma links and capability checks are excluded. A process launch does not prove that its requested action completed. Input, paths, arguments, tool output and custom commands are excluded. Recording stays in the current window's memory until discarded or the workspace is closed.

Use **Stop recording** and **Preview workflow**. The sequence becomes an editable draft after confirmation. Choose a unique template name and task IDs before saving or running. Recorded steps use the reserved `@kitweft:manual ` prefix. The runner never passes these steps to a shell. Resume a step to open its checkpoint, perform the action yourself in External tools, then confirm the observed result or leave it unresolved. Unattended triggers reject manual steps. The recording does not capture or replay mouse movements or keystrokes inside another application.

For an exact, unedited built-in step in the current run, **Review recorded tool** opens the matching tool after the checkpoint is registered. Kitweft discovers the installed executable again. Blender needs a fresh relative file path. Other supported built-ins prepare their literal arguments. Review the result and use the existing launch confirmation yourself. An installed tool can change between recording and playback. Recovered checkpoints never offer this shortcut because the earlier outcome may already have taken effect. A custom description remains a manual instruction.

## Craft Anything capabilities

Choose Craft Anything → Preview capabilities → Launch now. The app validates the executable again, requests the local capability list and displays the version and counts. The capability query is excluded from demonstration recording. The summary does not establish that every advertised tool can run. Raw engine metadata is omitted. A missing command, invalid JSON or response larger than 1 MiB fails the check. Clean-room mode is a CLI option, not a network sandbox.

The smoke example `cargo build --locked -p kitweft-core --example craft_capabilities` builds a separate checker. Run the resulting executable in an empty directory with the reviewed absolute CLI path as its only argument. The checker refuses a different discovered executable. On macOS with a temporary home and network denied, version 0.3.0 reported 315 tools, 17 toolsets and 18 engine entries. The empty workspace remained empty. The test did not register agents or run individual tools.

## Compare two screenshots with Craft Anything

In **Extensions**, select **Craft Anything → Compare two PNGs**. Pick two different, same-sized PNG files under the current project (up to 16 MiB and 32 million pixels each). Review both paths, their SHA-256 values and the executable before choosing **Run comparison**. Only select images you are willing to share with the installed CLI, including any embedded metadata.

Kitweft rechecks the files and stages temporary copies. It runs `--clean-room web-pixels-compare` with zero tolerance and checks the reported source hashes. The result shows a changed pixel count and percentage. The temporary directory and a cleared environment limit accidental exposure, but the external program retains your OS privileges. The operation is not recorded for workflow replay.

## Connect an additional local MCP server

In **Extensions**, select **Choose executable** and pick a trusted installed server. A blank display name is filled from the filename. You can also paste the absolute path. Leave arguments blank when none are needed. Enter one literal argument per line (for example, `--stdio`), without shell quoting. Spaces inside a line stay together. Blank lines and surrounding whitespace are ignored. Use a JSON string array such as `["--stdio"]` for exact whitespace, empty strings or arguments beginning with JSON punctuation. Choose **Check MCP settings** before registering. This static check does not start a process. It rejects workspace executables, recognized shell and package launchers, unsafe argument patterns, likely credentials, placeholders and world-writable executables on Unix. It cannot prove that a program is safe.

Choose **Review MCP registration**, check the resolved path, arguments and SHA-256, then choose **Confirm MCP registration**. The list refreshes and selects the registered server. This saves a discovery-only entry on this device for all projects. Choose **Preview MCP discovery**. Inspect the executable and arguments before pressing **Start and list tools**. **Register as general tool** allows ordinary execution and does not pin a registration digest. For an existing general tool, remove and re-register it through MCP review if discovery-only access is intended. General tool manifests cannot replace or export a discovery-only registration, even if the tool name differs only in ASCII case. To replace an MCP server binary, review the changed digest. To change registration type, remove the old registration explicitly first. Avoid placing secrets in registration fields.

Both manual and project MCP registration previews and the discovery preview show a SHA-256 digest of the selected executable. Kitweft computes it again before accepting that review. A mismatch requires a fresh preview, even when the file size and modification time are unchanged. The check uses the system checksum utility. If verification fails the action stops. The digest does not establish publisher trust, cover dependencies, or eliminate changes between verification and process creation.

Discovery uses a temporary working directory and home with a minimal environment. The server still runs with your OS permissions and may contact the network. Empty temporary directories are removed. No external agent configuration is changed. A server that depends on credentials, a particular working directory or an unlisted runtime may fail under this configuration.

Kitweft uses the [MCP initialization handshake](https://modelcontextprotocol.io/specification/2025-06-18/basic/lifecycle) and [paginated tool listing](https://modelcontextprotocol.io/specification/2025-06-18/server/tools) over stdio. It accepts protocol 2025-06-18, with a 12-second timeout, 4 MiB total response limit, 16 pages and at most 4,096 distinct names. The panel reports a count and version. It does not call tools, authorize server requests or keep the server running. HTTP endpoints are not supported.

For Craft Anything, pass `--mcp` after the executable argument to the smoke example. The installed 0.3.0 server advertised 29 tools under its default MCP configuration in a network-denied test. The broader CLI inventory is a different count.

To exercise the manual registration route, pass `--manual-mcp` instead. Use a new empty directory as both the working directory and the child process’s `HOME`, with a separate temporary directory outside it. The checker stores a test registration and local activity record there. It verifies that general execution is blocked, performs discovery, checks the receipt and removes the registration. Discard the test directory afterwards. Network isolation must be provided by the test environment.

In the network-denied macOS run, Craft Anything 0.3.0 returned 29 tools, including 8 marked read-only, 1 marked destructive and 2 marked open-world. These annotations can overlap. They are server claims, not independent safety checks. No individual tools were called.

## Register a server from a project

In **Extensions → Audit MCP settings**, choose **Review MCP registration** beside one eligible entry from `.mcp.json`. Only this explicit review resolves its local executable. Verify the path, publisher and arguments before choosing **Confirm MCP registration**. The entry is added to the user's Kitweft settings across projects. Kitweft does not edit the project file, install a package or launch the server during registration.

This shortcut accepts a direct server executable and no arguments or one of `--stdio`, `stdio`, `mcp`, `--mcp`, `--transport stdio` or `mcp --stdio`. Remote transports, environment blocks, headers and scripts requiring a launcher need separate configuration. Existing registrations are never replaced by the shortcut. Project imports are marked unsigned and limited to **Preview MCP discovery**. Review the resolved command and its origin before **Launch now**. Use **Remove registration** to forget the entry.

New project registrations store the reviewed executable SHA-256 in the local Kitweft settings. On later visits, a changed binary blocks discovery. Select **Review MCP digest** to compare the stored and current hashes. Verify the new release independently before choosing **Confirm new digest**. This updates only the saved hash for that registration across projects. It does not launch the server. Changes to the settings or binary during review invalidate the confirmation.

Older project registrations without a digest stay listed. Use **Review MCP digest** once to pin one before discovery is available. Manually registered general-purpose tools still require a fresh executable review for each MCP discovery. Local settings must be trusted and protected because they contain the reference hashes.

Discovery summarizes the server's [MCP tool annotations](https://modelcontextprotocol.io/specification/2025-06-18/schema#toolannotations) without showing server-provided descriptions. The counts can overlap. Missing, malformed or conflicting hints are flagged. A read-only hint is not a permission guarantee. The network-denied macOS probe of Craft Anything 0.3.0 reported 29 tools, 8 read-only hints, 1 destructive hint and 2 open-world hints. No tool was invoked.

**프로젝트 MCP 등록**은 확장 기능에서 MCP 설정을 점검하고 서버 한 개를 골라 **MCP 등록 검토 → MCP 등록 확정** 순으로 진행합니다. 프로젝트 파일은 그대로 유지하며 모든 프로젝트에서 사용하는 사용자 설정에 추가됩니다. 가져온 서버는 서명 미확인으로 표시하고, 별도 검토를 거쳐 기능 목록만 조회할 수 있습니다. 읽기 전용·파괴적 변경·외부 접근 표시는 서버의 자체 신고입니다.

## Batch configuration review

Choose **Audit MCP settings** in Extensions to inspect the user's Kitweft registrations and the selected project's `.mcp.json`. This check runs on demand without invoking a server. It treats custom registrations as potential stdio candidates, so an ordinary tool with project placeholders can require changes for MCP use. Project declarations are checked as text only. The audit does not follow the configured program paths or remote endpoints. It flags environment and header declarations, relative paths, recognizable launchers, unsupported transports and high-risk argument patterns. Reports omit argument values, headers, environment values and URLs.

The audit blocks registration when a name already exists locally or project names differ only by ASCII case. Recheck after editing the configuration. Duplicate JSON keys, including escaped equivalents, invalidate the file. An unreadable local registry must be fixed before registration.

Recognized credential arguments are rejected before manual registration, manifest import and export. Older registrations remain accessible for inspection and removal. Static checks are heuristic. They cannot certify an executable or detect every secret. Recheck after external configuration changes.

## REA inventory

If the Codex-managed npm package is present at `~/.codex/tools/npm/rea/node_modules/rea-agents/scripts/rea.mjs`, Extensions offers **REA (MCP)**. Kitweft checks file presence at discovery. **Preview MCP discovery** resolves Node and the entry point, rejects workspace programs, and records the script bytes for revalidation. Review the displayed paths and arguments before starting. The preview does not authenticate the package dependencies.

This adapter only negotiates MCP and counts advertised tools. It does not supply an analysis target, execute an analysis, modify your agent settings or inherit your configured credentials. A network-denied macOS check of REA 6.7.0 reported 207 advertised tools with no tool calls. The smoke test's OS sandbox is separate from the normal app. An approved server in the app still executes with local OS permissions.

## Local tool activity

Choose **Tool activity** in Extensions to inspect the 50 most recent confirmed tool requests for this project. The executable identifier beside the confirmation matches the identifier in the local record. The identifier refers to an executable path and can be shared by multiple registrations. It does not identify a particular build or verify a publisher.

The local ledger stores a UTC timestamp, project and executable identifiers, tool category, direct or workflow origin, operation and outcome. It omits custom registration names, file paths, command arguments, server replies and error text. These records are excluded from usage history exports. A started process is not evidence that its task finished. A returned report is recorded separately. A confirmed request can still be blocked by a changed policy or registration.

If Kitweft cannot record approval, it blocks the request before launching the program or opening the link. If the outcome cannot be recorded after launch, Kitweft does not repeat or undo the operation. Check the result and the target before trying again. An entry with an unconfirmed outcome is not proof of failure. The ledger is a local history, not a tamper-resistant security log.
