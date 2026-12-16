# Reviewed harness library

The inventory lists names, declared versions, and conflicts from existing Codex and Claude directories. It does not read or activate their contents.

The managed library stores user-reviewed UTF-8 Skill and agent text under the current user's `.kitweft/harness-library` directory. Each entry belongs to one canonical project and either the project scope or one named role. A provenance label and version accompany every installed copy. Search shows historical versions and the currently selected version. Installing a new version keeps older copies, allowing an explicit rollback. Removing the active selection deactivates the package while preserving version history.

For a local file, preview the complete source text. The installer compares the source with that preview and rejects a changed file. It rejects symlinks, oversized or non-UTF-8 input, invalid package names, and MCP configurations. A role can attach only a selected version. Mission retrieval can request a pinned version and fails if that version is no longer selected. Retrieved text is bounded to 128 KiB and remains untrusted data. It requires explicit user review before use as AI context.

The library never writes to an external harness directory, edits third-party settings, installs an MCP server, executes package content, or turns a scanned declaration into an active package. Nothing in the library is sent to an AI provider by installation or search alone.

## Move a reviewed version selection

In **Harness tools**, choose Skill or Agent, enter its name and role (blank
for the whole project) and provide a new absolute JSON path. **Preview selection
export** shows the active version, SHA-256 and destination. Choose **Confirm
selection file** after checking those details. Outbound handoff must be allowed.
The destination must support hard links and an existing file is never replaced.

The file contains a format version, package type, name, role, version and content
digest. It excludes package text, source labels, project paths, permissions,
MCP settings and credentials. Use non-sensitive identifiers and review names
before sharing. A digest checks equality, not publisher identity.

In the destination project, install and review the same package version locally
first. Choose **Preview selection import** and confirm the change. Kitweft
rechecks the file, content and previous selection under a local lock. A missing
package or mismatched digest blocks import. Keep the generated JSON unchanged.

**Undo last selection import** restores the previous local version or inactive
state if the imported selection is still current. This shortcut lasts for the
current panel session. The installed versions remain available for manual
rollback after restart. No external harness is changed.

## Import a pinned GitHub document

Choose **Harness tools**, select Skill or Agent, and enter the local name, version and optional role. Paste a GitHub Markdown permalink into **Local file or GitHub Markdown permalink**. Use the form `https://github.com/OWNER/REPO/blob/FULL_COMMIT_SHA/path/SKILL.md`. The commit must contain 40 hexadecimal digits. Paths accept ASCII letters, digits, underscores, periods, hyphens and directory separators. The complete URL is limited to 200 bytes.

**Preview GitHub** uses the current GitHub CLI account to read the commit, tree and blob. It refuses incomplete trees, symbolic links, executable files and documents over 128 KiB. The URL replaces the local provenance label. Check the publisher and read the entire document. A commit pin identifies a revision but does not establish publisher trust. Some hidden characters and likely secrets are blocked, but review is still necessary.

**Install reviewed version** saves the previewed bytes and selects the version locally without another download. Changing the URL, type, name, version or role requires a matching review. To update, review a new commit under a new local version. Select the earlier version to roll back. No companion scripts, dependencies or additional files are downloaded.
