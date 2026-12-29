# Backup Admin (Leptos)

The native module owns the installation-wide read-only archive catalog at
`/modules/backup`. It uses the platform DataGrid and cursor navigation with
no inferred total; both locales use owner messages. The embedded hydrated
profile calls the native Backup read port through `/api/fn/backup/overview`;
the CSR profile uses the owner GraphQL operation via rustok-graphql.

An ordinary tenant session does not grant host authority. A deployment must
provide independently authenticated host Read or Manage ingress to the
actual API request; the browser never stores or constructs a host token.
The workspace loads after hydration, rejects stale session/page results and
does not include privileged data in pre-rendered HTML.

## Known limitations / pending implementation

The scriptless standalone SSR document does not yet provide the catalog;
interactive embedded/CSR and Next routes are the target of this increment.
The targeted browser profile uses the existing compiled Core CSR host with
a real isolated catalog; it separately probes the mounted native endpoint.
The schedule editor loads the Manage-only settings on explicit request.
It uses the shared Button, Card, Label, Checkbox, Input and Select controls.
CSR uses the canonical settings/change documents via rustok-graphql; native
uses the authenticated `/api/fn/backup/schedule-settings` and
`/api/fn/backup/change-schedule` endpoints. UTC input is converted to exact
epoch seconds in the transport-neutral model. Missing authority or store
prevents edits; only enrolled vault UUIDs are selectable. A synchronous
per-session command lease preserves the exact request UUID/payload on
uncertain reply and always re-observes current configuration. Explicit
discard after review does not undo a possible prior commit. Receipt
validation checks the exact revision and fields, no capture/restore flags.
No create-now, delete, restore or cutover actions are admitted.
Schedule client checks and real browser mutation acceptance are pending.
[Admin 52115344557](https://github.com/RusTokRs/RusTok/actions/runs/52115344557) passed the embedded CSR and Next catalog cases, separately mounted native overview and unchanged catalog (26 archives). The new schedule browser gate uses distinct Read/Manage credentials, two real enrolled fixture vaults, actual lost-response replay and mounted native schedule deny/allow/replay; it remains pending. Deployment ingress admission remains open. See the [owner plan](../docs/implementation-plan.md) and
[FFA guide](../../../../docs/UI/module-package-implementation.md).

The manual capture panel is separate from the primary shared catalog grid and
schedule editor. It obtains the explicitly configured destination from the
Manage-only owner, creates one deliberate request UUID, shows its exact
status and permits cancellation only while pending. A lost response retains
the exact request and destination; a definite first refusal is not an accepted
request, and a later refusal cannot settle an uncertain earlier request.
Keep the request ID for explicit status lookup across reloads. An unavailable
or denied status removes the visible old result; no automatic mutation replay
or new UUID is generated on retry. The owner status, not client optimism,
controls the published digest and refresh of the shared catalog. The native
server functions and direct CSR GraphQL use the same typed owner. Status
refresh is explicit; no worker liveness is inferred. Targeted owner, native,
portable and real browser acceptance are pending.

The archive digest in the existing catalog grid opens a read-only Restore
review. The typed `archive_sha256` URL selection is independent of the
catalog cursor and is cleared on explicit close/navigation/refresh. The
module comparison uses the shared DataGrid, archived requirement and observed
registry versions, and distinguishes absent always-on/optional, registered
and additional target modules. The mounted native function obtains the trusted
host registry from the existing server context after host Read admission;
CSR uses the canonical owner GraphQL document and portable decoder. Missing
archive/passport, denial and unavailability are distinct. Registry comparison
does not prove tenant activation, migration compatibility or restore authority.
No archive is opened or restored by the page.

[Admin 52249435701](https://github.com/RusTokRs/RusTok/actions/runs/52249435701) on `5ec5363` passed both exact owner jobs (including actual compiled Core SSR registration) and all six real Chromium scenarios (54.5 s). Both existing shared grids displayed the exact ordered archive module comparison; the mounted native review, host permission refusal, URL/cursor selection, schedule and manual request replay/cancellation passed. The independent PostgreSQL assertions verified 26 unchanged archives, two schedule revisions, two manual requests, and no claims or publications. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52249435701/artifacts/18034825253).
