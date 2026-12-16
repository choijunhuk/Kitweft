# Ordered Worktree integration

## Compare saved changes

Choose **Compare from here** in Worktrees, then **Compare edits** on another row. Two completed Codex edit assignments can also be compared from Mission control. Kitweft rechecks the repository, paths, branches and HEADs and compares the saved working trees against one merge base. The report includes net committed, staged and unstaged changes. It excludes unsaved editor drafts and ignored files. Changes that cancel each other between the index and worktree have no net effect.

Line numbers refer to the common ancestor. Insertions use the gap after a line. Adjacent edits and possible file or directory collisions need review. Binary, newly added and untracked files can lack comparable line ranges. On macOS, existing files with different Unicode spellings are checked against filesystem identities. These warnings cannot predict every Git merge conflict. Refresh and compare again after editing.

For two clean linked branches, **Prepare integration order** copies their names into an empty Integration order field. Edit the draft before previewing. No test, merge, commit or push starts at this point.

## Test an order

Choose two to eight distinct local branches in the desired dependency order. Kitweft resolves each branch against the previous temporary result. A conflict stops the preview and names the branch. Preview commits are Git objects without branch references. Existing branches and worktrees remain untouched during preview and testing.

Run one trusted command in the temporary combined tree. Kitweft records the base commit, every branch commit and resulting tree, the temporary test commit, exit status, and whether the test workspace stayed clean. Output with exit code zero is verified only when the tested tree and branch commits are unchanged and temporary worktree cleanup succeeds. Generated or changed files cause the temporary worktree to be retained for inspection.

A verified ordered test permits review and Stage of the first branch only. Stage rechecks the original checkout, base, every ordered branch commit and intermediate tree and checks that its index tree equals the tested first-step tree. It does not commit or push. After committing that first merge, preview and test the remaining branches again against the new base. Any branch or base change invalidates the earlier ordered result.

This flow does not delete user worktrees or uncommitted files. The test command runs with the current user's permissions in an isolated Git worktree, so review the command before starting it.

## When a passing command cannot verify a tree

Kitweft checks Git index visibility before testing staged files, accepting their evidence, starting a reviewed merge, switching branches, assigning clean edit worktrees and removing managed worktrees. A sparse checkout, an unresolved entry, `skip-worktree` or `assume-unchanged` can hide differences. Review these flags with `git ls-files -v`. Kitweft leaves your flags unchanged.

Temporary checkout tests run with your normal user permissions and share Git metadata with the repository. Run only trusted commands. Kitweft compares Git object IDs for the repository config, worktree config, local exclusions, attributes and sparse checkout settings. A change invalidates the result. If the temporary checkout cannot be verified clean, inspect the retained path shown in the test output. Review any shared setting changes yourself before retrying. Kitweft never restores settings automatically.

These checks compare snapshots. They cannot detect every change reverted between checks, external configuration includes, filter behavior or files read outside the checkout.

Changing the test command or ordered branch list hides actions that depend on the displayed result. The output remains available as history. Restore the reviewed inputs or run the new test. A mismatch in Git state still requires fresh review even if the text fields match.

## Save and restore tracked work

Choose **History → Review stash**. Inspect the staged and unstaged patches. **Cancel** leaves the changes in place. **Confirm stash** rechecks the branch, commit, index, tracked patches and previous stash before asking Git to save the tracked changes and return those paths to HEAD. Save editor buffers first. Untracked and ignored files are excluded. A replacement that could be overwritten, a hidden index entry, a submodule change or an unfinished Git operation blocks creation. Git history output is bounded to 2 MiB per command.

Select the saved entry to see its details. Applying it requires a clean checkout and a separate confirmation. Git restores the index as well as the working copy. The stash remains available even on a conflict. If an operation times out or reports a partial result, review the history and working files before retrying. Avoid simultaneous changes from another Git client during confirmation.
