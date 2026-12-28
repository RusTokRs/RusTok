# Backup Admin (Next.js)

Module-owned installation-wide Backup overview at `/dashboard/backup`,
registered by the host's existing module registry. It uses DataTableStatic,
DataTableCursorPagination, the host GraphQL gateway and Fluent catalogs.
The host's authenticated operator ingress must present its separate host
credential; no token is written into the browser or derived from tenant roles.
Read refusal, unavailable control store and empty catalog are distinct states.

The overview itself remains read-only. The separate operator schedule form
loads the Manage-only settings explicitly through the shared GraphQL gateway.
It uses the host's existing shadcn Button, Card, Label, Checkbox, Input and
Select controls, not bespoke controls. The form uses UTC date/time, enrolled
vault IDs and bounded hour interval. A single synchronous mounted-scope lease
keeps the exact request ID/payload through uncertain responses; it validates
the receipt and re-observes current settings before editing again. Discarding
a retry after review does not undo a possible earlier change. No capture,
retention deletion or restoration is authorized. Schedule client and actual
browser mutation evidence remain pending. The real catalog browser gate passed both clients and unchanged catalog in [Admin 52115344557](https://github.com/RusTokRs/RusTok/actions/runs/52115344557). The new schedule gate tests tenant/Read refusal, actual Manage change, lost response followed by exact retry and readback; evidence is pending. Production ingress provisioning is tracked by the [Backup owner plan](../../../../crates/modules/rustok-backup/docs/implementation-plan.md).

Manual capture uses the existing shared Card, Button, Input and Label below
the catalog. The configured destination is independent of the repeating
schedule. A request's ID remains visible while its owner state is pending or
uncertain; re-observe it or retry exactly, and cancel only an unclaimed
request. The shared authenticated GraphQL client validates response identity,
lifetime, state, claim, archive digest and false authority flags; a terminal
published status refreshes the shared catalog. No browser credentials or
request IDs are persisted. Keep the request ID for explicit status lookup
after reload. Targeted browser acceptance is pending; this UI does not
execute capture in the serving process or attest worker liveness.

Selecting an archive digest opens a read-only Restore review via the typed
`archive_sha256` URL key, cleared on close/navigation/refresh. The existing
DataTableStatic displays the validated module comparison; it separates missing
always-on and optional owners, additional target owners, declared requirements
and observed versions. The shared authenticated gateway sends only the exact
digest and validates the report before rendering. Missing passport, missing
archive, permission refusal and unavailable control have distinct messages.
No migration, tenant activation or restoration authorization is inferred.
[Admin 52249435701](https://github.com/RusTokRs/RusTok/actions/runs/52249435701) on `5ec5363` passed both exact owner jobs (including actual compiled Core SSR registration) and all six real Chromium scenarios (54.5 s). Both existing shared grids displayed the exact ordered archive module comparison; the mounted native review, host permission refusal, URL/cursor selection, schedule and manual request replay/cancellation passed. The independent PostgreSQL assertions verified 26 unchanged archives, two schedule revisions, two manual requests, and no claims or publications. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52249435701/artifacts/18034825253).
