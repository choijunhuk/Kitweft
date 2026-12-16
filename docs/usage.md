# AI usage and local recommendations

Kitweft records only local request counts, reported tokens, estimated or reported cost, and approval outcomes. A missing value remains unknown. The Usage panel shows daily and monthly totals in UTC, plus recorded-spend caps across all workspaces.

The totals, spending caps and recommendations share one SQLite read snapshot.
Use **Refresh** for new records. Changing language redraws the last snapshot
without contacting a provider. A dash means no amount was reported. A leading
`≥` marks a known subtotal when some requests lack token or cost data.
The missing-data counters count requests, not individual tokens or dollars.

A provider suggestion uses this project's monthly records only when the most recent observation is within 14 days. Under an active recorded-spend cap, missing cost data prevents a suggestion. The panel checks a typical recorded request against the remaining recorded budget and leaves provider choice to the user when that amount may not fit. A reached cap stops suggestions. Another provider with qualifying local evidence may be suggested when the preferred one does not qualify.

These are local observations. The recommendation excludes Codex when its connected client reports an exhausted window at refresh. It cannot verify balances, in-flight charges or external billing state.

**Claude Code** can report a [rate limit event](https://code.claude.com/docs/en/agent-sdk/typescript#sdkratelimitevent) during a direct request or a Mission role request. Opening or refreshing Usage shows the latest event for this workspace window for up to five minutes or until its reported reset, whichever comes first. A rejection temporarily excludes Claude Code from suggestions. A warning leaves it eligible. The approximate percentage applies to the reported limit window, not to the account balance. No percentage is shown when utilization is unavailable.

Within the same workspace window, a fresh Claude rejection also blocks new Claude role launches, including in replacement plans. You can explicitly retry a direct request. When requests overlap, the most recently started completed request takes precedence. A completed request with no event leaves the limit unknown. A connected Codex client reporting exhaustion also blocks new Codex role launches. Running tasks are not cancelled, and switching providers requires another review. Refreshing Usage never sends a new request, and closing the window discards the observation. The suggestion does not authorize sending project data or starting an agent. Review the destination and permissions before each provider switch.

## Match a saved role to a task

In Mission, set a role's expertise, difficulty and model, then save its profile.
In Usage, enter expertise terms or select a difficulty and choose **Suggest model**.
Each term must match a whole expertise keyword, ignoring case. Separate terms with spaces or commas. Invalid profiles are skipped and counted. Difficulty must match
exactly when selected. Existing profiles without a difficulty remain available
under **Any difficulty**. Clearing both filters returns to provider suggestions.

The budget and history checks apply to matching providers only. When several
roles use the suggested provider, Kitweft shows all their model selections.
The ledger cannot compare prices or results between models on the same provider.
No prompt is sent and no profile or permission is changed by a suggestion.

## Project activity

The Usage panel lists up to 100 recent local usage and Codex approval decision events for the selected project. Filter by provider or show all events. Each row shows its local database event ID, source, UTC timestamp and numeric usage or decision outcome. It does not contain prompt text or executable commands. An event ID identifies the stored row in this database and can change when records are imported into another database. The queued flag is historical approval delivery evidence, not an active queue. Budget limits remain global across workspaces.

## Codex account windows

Choose **Usage** in the Codex panel to request the account snapshot. Each reported window shows the used percentage, its remaining share and, when supplied, time to reset at render time. After a reset, refresh usage to obtain a new value. An account change clears the snapshot. Updates for a different limit ID do not replace the selected bucket. The snapshot stays in memory and does not change spending caps or authorize a different provider.

When a reported window reaches 100%, the connected Codex client blocks new prompts before starting a turn. If no reset time was supplied, request a fresh reading. Kitweft does not interrupt an existing turn or automatically submit a prompt to another provider. Independent CLI processes and separate agent sessions do not share this snapshot.

## Partially reported usage

For OpenCode, Kitweft counts one completion per nonempty step ID. When a step omits its input or output token count, the total for that direction stays unknown. If only some steps report a price, Kitweft shows the known subtotal as a lower bound and includes it in recorded spending. Incomplete requests cannot qualify a provider for the lowest recorded cost recommendation. A reported amount is not proof of a final invoice.

History format 3 keeps the partial-cost flag. Existing records and format 1 or 2 files lack this flag, so Kitweft cannot reconstruct whether their original CLI responses were incomplete. Keep the original archive if an older Kitweft version must read it.
