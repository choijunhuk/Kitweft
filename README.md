<p align="right"><strong>English</strong> &nbsp; / &nbsp; <a href="README.ko.md">한국어</a></p>

<p align="center">
  <a href="https://choijunhuk.github.io/Kitweft/?lang=en"><img width="100%" src="docs/brand/banner.svg" alt="Kitweft — Your entire development ecosystem. One place."></a>
</p>

<p align="center">A native Rust desktop workspace for your projects, terminals, Git and AI coding agents.</p>
<p align="center">
  <a href="https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-macos-universal-preview.zip"><img src="docs/brand/download-en.svg" width="206" alt="Download for Mac"></a>
</p>
<p align="center"><a href="https://choijunhuk.github.io/Kitweft/?lang=en">Website</a> &nbsp; · &nbsp; <a href="https://choijunhuk.github.io/Kitweft/guide.html?lang=en">Guide</a> &nbsp; · &nbsp; <a href="https://github.com/choijunhuk/Kitweft/releases/tag/v0.1.0-dev.6">Release notes</a> &nbsp; · &nbsp; <a href="https://github.com/choijunhuk/Kitweft/discussions">Discussions</a></p>

<p align="center">
  <a href="docs/site/assets/workspace-en.gif"><img src="docs/site/assets/workspace-en.png" width="100%" alt="Kitweft split editors and live Git terminal"></a>
  <br>
  <a href="docs/site/assets/workspace-en.gif">▶ Watch the 8.5-second walkthrough</a>
</p>

## Get started

**v0.1.0-dev.6 · Limited preview**

[Mac · Apple Silicon ZIP](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-macos-universal-preview.zip) · [SHA-256](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-macos-universal-preview.zip.sha256) · [Install and roll back](docs/packaging.md#local-installation-and-recovery)

[Windows x64](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-windows-x64-preview.zip) · [SHA-256](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-windows-x64-preview.zip.sha256)

[Linux x86_64](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-linux-x86_64-preview.tar.gz) · [SHA-256](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-linux-x86_64-preview.tar.gz.sha256)

Unsigned Windows and Linux previews. Tested on GitHub runners only. Use a test project and keep OS protections enabled.

This preview is ad hoc signed and has no Apple notarization. macOS may block launch. Start with a test project and keep backups. Intel Mac, Windows and Linux still need device testing.

### Try it in your project

Open a folder and describe a task on Home. Pick an installed AI, then select **Review your request**. Check the destination before you confirm. Expand **Developer settings** for the full toolbar.

| Task | How it works |
| --- | --- |
| Switch context | Press <kbd>⌘ K</kbd> or <kbd>Ctrl K</kbd> and type `#` for open work or `@` for recent projects. |
| Review code | Split files side by side, comment on changed lines and share only those lines for AI review. |
| Run services | Review shell commands, inspect ports and follow a service’s output in its own terminal. |
| Connect an MCP server | Search for `MCP` in **All tools**, choose the installed executable and [review its digest](docs/extensions.md#connect-an-additional-local-mcp-server) before registration. |
| Delegate work | Choose a provider for each role and track reported tokens, cost and usage limits. |

**AI connections** · Codex, Claude Code, Gemini CLI, Antigravity (agy), OpenCode, Aider and Ollama. Some providers require a separate installation or login and may charge for requests. [Compare capabilities](docs/agents.md)

## Run locally

Install Rust via rustup and the [native build tools](docs/workspace.md#run-locally) for your OS. From the repository root, run

```sh
cargo run --locked -p kitweft-desktop -- /path/to/project
```

## Checks

```sh
cargo xtask check
```

[Workspace manual](docs/workspace.md) · [Permissions](docs/permissions.md) · [Packaging](docs/packaging.md) · [Verification record](docs/verification.md)

---

[Report a bug](https://github.com/choijunhuk/Kitweft/issues) · [Product specification](docs/Kitweft.md) · [AGPL-3.0](LICENSE) · [GPUI input example license](docs/licenses/GPUI-APACHE-2.0)
