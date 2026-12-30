# Backup owner implementation plan

## FBA/FFA status

- Canonical target owner: required native Backup (backup, rustok-backup).
- Current scope: independent PostgreSQL recovery operation journal and
  standalone owner initialize/status CLI plus immutable archive byte index and
  bounded lookup/list CLI backed by the optional typed archive adapter.
  Mandatory Core registration and the bounded independent control-schema health
  diagnostic are verified. Host-authorized read-only operator overview is
  implemented through the published ports package and mandatory Core GraphQL
  root; targeted runtime evidence for the new overview and CLI is verified. Both
  Admin packages are wired; catalog and schedule browser evidence is verified.
  No application migrations.
- Public operator entry through typed owner ledger and independent recovery
  adapter. The execution adapter must authenticate the signed reviewed
  inputs and operator before calling write methods.
- Storage: separate pinned private PostgreSQL control cluster; immutable
  operation binding and append-only evidence phases, no application table
  dependencies and no event replay.
- Pending: current platform operator/RBAC, authenticated controller
  placement/revocation and rollback evidence, durable request/attempt
  claims, complete recovery/capture, remote vault, hold authorization and retention execution,
  production deployment of the standalone schedule executor and external writer
  coverage, hydrated/scriptless browser parity and connected create/retention/restore UI and CLI.
  Do not declare serving or perform cutover solely from the ledger.

Follow the [Core Backup decision](../../../../DECISIONS/2026-12-26-core-backup-and-offline-restore.md)
and [HARD-304](../../../../docs/verification/PLATFORM_HARDENING_IMPLEMENTATION_PLAN.md).
[Run 52008424888](https://github.com/RusTokRs/RusTok/actions/runs/52008424888) passed 21 exact targeted invocations and formatting, including actual three-cluster recovery checkpoint replay and conflict refusal. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52008424888/artifacts/17934694816).

Catalog initialization, registration of actual verified bytes, bounded list/replay/refusal and immutable records passed [Run 52013775613](https://github.com/RusTokRs/RusTok/actions/runs/52013775613) on `c6999da2` (21 targeted invocations and scoped formatting). [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52013775613/artifacts/17937003583).

Managed local Unix vault enrollment and create-only archive publication with durable readback and immutable independent copy records are implemented. Actual copy verification, conflict and interruption/reconciliation passed [Run 52018734407](https://github.com/RusTokRs/RusTok/actions/runs/52018734407) on `6099701a` (21 targeted invocations and scoped formatting). [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52018734407/artifacts/17939564202).

Immutable manual hold identity/release history and bounded read-only retention candidate review are implemented. Historical managed-copy count, registration age, active holds and every recovery journal reference protect review; deletion authority is always false. [Run 52058458408](https://github.com/RusTokRs/RusTok/actions/runs/52058458408) on `5d3a8e63` passed all 22 targeted invocations and scoped formatting. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52058458408/artifacts/17954973371).

Installation-wide UTC interval schedule revisions and exclusive durable firing claims are implemented; disabling does not disable Backup. The one-shot quiesced adapter now binds a new claim to a pinned source, captures actual archive bytes through the canonical utility, and writes terminal publication evidence after durable vault readback. Pending automated complete owner staging/writer fencing, authenticated operator/worker and scheduling runtime. [Run 52067350241](https://github.com/RusTokRs/RusTok/actions/runs/52067350241) on `8989e5b3` passed all 24 exact targeted invocations and scoped formatting. The independent PostgreSQL schedule fixture verified concurrent claims, revision conflict refusal and restart replay. The one-shot fixture refused a substituted source identity, captured the actual PostgreSQL dump and staged Storage object, verified its durable vault copy and immutable publication, replayed the receipt without a second capture, refused another claim for the same slot and refused to silently recreate a missing published copy. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52067350241/artifacts/17959164923).

The automatic native Local Storage staging path now copies all canonical physical objects under an independent root pin and re-observes source metadata after staging and database capture. Global writer exclusion, complete external owner staging and automatic scheduler remain open; [Run 52071281207](https://github.com/RusTokRs/RusTok/actions/runs/52071281207) on `7f7fedd` passed all 25 exact targeted invocations and scoped formatting. Exact Local Storage staging accepted regular and zero-length files, refused wrong root, symlinks, hardlinks, hidden entries and observed same-length change; the scheduled PostgreSQL capture copied the real pinned root without a caller object list and independently matched the archived keys and bytes against that root. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52071281207/artifacts/17959974142).

The native Local Storage capture path now acquires and verifies an actual PostgreSQL table-write fence through staging and dump, with bounded contention refusal and rollback release, independent of external writer/mount authority. [Run 52073085894](https://github.com/RusTokRs/RusTok/actions/runs/52073085894) on `deda7cbc` passed 26 exact targeted invocations and scoped formatting. The actual PostgreSQL capture held the fence; an independent writer was blocked, reads remained available, existing contention refused within the bounded wait and rollback/session exit released the locks. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52073085894/artifacts/17962150340).

Explicit local Docker writer roster and immutable stop/resume checkpoints are integrated into due-capture execution, retaining original running/stopped states and refusing unresolved publication or abandonment. External/fleet completeness and RBAC remain pending. [Run 52075225629](https://github.com/RusTokRs/RusTok/actions/runs/52075225629) on `04dff628` passed all 26 exact targeted invocations and scoped formatting. The disposable Docker fixture stopped the initially running container, retained the previously created/stopped container, captured the actual PostgreSQL + Local Storage bytes and resumed only the original running writer with durable stop/resume checkpoints. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52075225629/artifacts/17962561563).

The explicit interrupted managed-writer reconciliation path records intent and observed restored running/stopped state, refuses concurrent claim operations, and allows abandonment only after verified reconciliation, never archive publication. [Run 52078878572](https://github.com/RusTokRs/RusTok/actions/runs/52078878572) on `24c87420` passed all 26 exact targeted invocations and scoped formatting. The real disposable Docker fixture interrupted after clean stop and before the drain checkpoint, refused concurrent reconciliation and premature abandonment, restored only the original running writer, retained the stopped writer, replayed the immutable observation without a second start and refused successful publication before explicit abandonment. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52078878572/artifacts/17963579697).

Standalone managed Backup schedule worker and one-poll timer entry point now consume the same due-slot authority and reject automatic replay. Cooperative SIGTERM waits for an in-flight attempt to finish. Runtime deployment admission, full external coverage, operator authorization and connected clients remain open; [Run 52081093376](https://github.com/RusTokRs/RusTok/actions/runs/52081093376) on `73f3e978` passed all 26 exact targeted invocations and scoped formatting. The real standalone worker waited on the database clock, acquired the due claim, received SIGTERM while the claim was outstanding and completed archive publication and writer resumption before exiting successfully. Idle and blocked ticks accepted deliberately invalid source configuration without invoking capture. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52081093376/artifacts/17965096807).


Core registration on `97c86f943128d078f4d5453bead7e1be233f8a77` passed
[Platform Backup Core run 52084753845](https://github.com/RusTokRs/RusTok/actions/runs/52084753845)
(3 exact invocations: no configuration, compiled mandatory membership and
tenant-disable/manifest-withdrawal refusal, Core/Digital Case composition) and
[Platform Backup Roundtrip run 52084753971](https://github.com/RusTokRs/RusTok/actions/runs/52084753971)
(26 invocations, formatting, actual pinned PostgreSQL control-schema health
and wrong-pin degradation). [Digital Case composition checks](https://github.com/RusTokRs/RusTok/actions/runs/52084754036)
also passed. These results do not establish connected operator access or serving
authority.

The new read-only operator overview accepts only an independently authenticated
host Read or Manage scope. It returns bounded archive catalog facts and current
schedule/claim diagnostics from one pinned repeatable-read, read-only snapshot.
The reusable GraphQL document queries the same owner read port; unknown or
invalid control configuration fails closed with a redacted error. No tenant
permission, supplied identity or GraphQL context injection grants host access.
Connected CLI/Leptos/Next consumers, mutation admission and current credential
provisioning remain separate steps; read evidence cannot approve capture,
deletion or restore.

Connected CLI slice: the mandatory distribution registry selects the owner-local
[`rustok-backup-cli`](../cli/README.md) adapter. The explicit-target
`backup overview` command uses only the existing GraphQL operation and typed
read port; no local runtime/database initialization, no tenant-scope authority,
no secret in command arguments or returned messages. HTTPS is required except
numeric loopback HTTP; redirects, environment proxy forwarding and unbounded
responses are refused. The exact stock Core CLI and real owner GraphQL/PG
fixture are included in targeted CI. [Operator read run 52089702082](https://github.com/RusTokRs/RusTok/actions/runs/52089702082)
stopped before GraphQL execution: the preceding operator read fixture
expected two catalog entries after a retention test that had actually added
three. The corrected fixture asserts all five entries and scans every page,
preserving the same denial and no-mutation assertions.

Corrected operator/CLI evidence: [Platform Backup Core 52091637961](https://github.com/RusTokRs/RusTok/actions/runs/52091637961)
passed both jobs (five exact targeted invocations and the portable dependency
graph); [Platform Backup Roundtrip 52091637954](https://github.com/RusTokRs/RusTok/actions/runs/52091637954)
on `dceef4ac` passed all 29 exact invocations and scoped formatting. The
actual stock Core CLI traversed all five catalog entries via the owner
GraphQL/independent PostgreSQL fixture, rejected invalid credentials and
redirects, and did not initialize the deliberately unavailable app DB.

Admin acceptance: both Leptos and Next Admin must expose a primary backup
catalog table with the existing RusToK table/grid system, canonical controls,
locale and design tokens. Reuse `rustok-grid` / `rustok-grid-leptos` (DataGrid)
and the Next host `@/widgets/data-table` primitives (DataTableStatic or
DataTableShell with appropriate existing pagination/actions). Do not implement
a bespoke table, pagination or button system. Display exact archived metadata,
schedule and outstanding claim status from the same typed overview. Missing
operator authority and unavailable control store need distinct safe states.
Create/restore/retention actions are separately admitted, not enabled by this
read-only table.

Read-only Admin increment: manifest-owned `/modules/backup` and registered
`/dashboard/backup` consume the owner overview with shared controls:
GridCursorPagination / DataTableCursorPagination, preserving the exclusive
digest cursor without fabricating a total. Display seven catalog fields,
distinct permission/store/empty states, current schedule and unresolved
claim. The native hydrated server function calls BackupReader under the
current request scope, and CSR and Next use the published GraphQL operation.
No browser-supplied host identity, embedded host token or SSR-serialized
privileged data is introduced. The scriptless standalone document still
needs a supported operator workspace; hydrated browser acceptance remains
open. Do not substitute tenant roles for host authority.

Evidence on `31ee68c4618d47c0dbc4ab618c33dc9d5461f458`:
[Platform Backup Core 52101222017](https://github.com/RusTokRs/RusTok/actions/runs/52101222017)
and [Roundtrip 52101222035](https://github.com/RusTokRs/RusTok/actions/runs/52101222035)
passed both Core jobs and all 29 exact PostgreSQL/CLI invocations. In
[Admin 52101222136](https://github.com/RusTokRs/RusTok/actions/runs/52101222136),
Next passed the owner API tests, localized shared table rendering, host type
check and lint. Leptos passed all five targeted invocations (owner cursor,
localized error/columns, native refusal, actual shared-grid render and Core
registration), both WASM compile profiles and the CSR dependency guard.
The final scoped formatting step could not execute because the minimal
runner toolchain lacked rustfmt; the workflow now explicitly installs it.
This was a CI provisioning failure, not a failed functional test.

The next acceptance check reuses the existing Core browser host composition.
Before serving, the CI fixture creates a second physical PostgreSQL control
cluster, captures the migrated disposable application's PostgreSQL dump and
journal, packs 26 real archives with distinct synthetic object bytes and
registers each exact digest via the archive utility. Both actual browser
clients (embedded Leptos **CSR**, external Next Admin) must reject the same
authenticated tenant administrator without host scope, traverse 25 + 1
catalog records and return to the first page using platform cursor controls,
then remove observed rows after the independent Read ingress credential is
withheld. The same Leptos-authenticated session also exercises the mounted
native server function independently, so the CSR browser result is not
misrepresented as native hydration evidence. No simulated API response,
production data, credential artifacts or write authority; catalog before/after
must be identical. Standalone scriptless/hydrated document acceptance is separate.

[Admin 52106522531](https://github.com/RusTokRs/RusTok/actions/runs/52106522531)
on `078904d` passed both owner UI jobs including scoped formatting. The
external Next browser scenario passed all catalog/authority/pagination
assertions against the real fixture; the embedded Leptos case stopped at
the sign-in document before catalog access. The reviewed Core authentication
profile passed independently and supplies the explicit tenant ingress header,
which the Backup browser harness omitted under header-only tenant resolution
with fallback disabled. The harness now matches that profile and asserts the
routed login document status; no authority or catalog assertion has been
relaxed. [Roundtrip 52106522489](https://github.com/RusTokRs/RusTok/actions/runs/52106522489)
passed all 29 exact invocations. Repeat [Admin 52115344557](https://github.com/RusTokRs/RusTok/actions/runs/52115344557)
on `dd44dfc` passed all three jobs, including both actual Chromium cases (embedded Leptos CSR and external Next). Both traversed the exact 25 + 1 records and returned, denied tenant-only access, removed rows when Read ingress was withheld; the mounted native overview separately passed deny/allow with the same tenant session. The real catalog was byte-identical before/after. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52115344557/artifacts/17980083974). No hydrated browser, scriptless standalone or production ingress authority is inferred.

The scheduled-vault cold-restore acceptance is now implemented in the
existing exact scheduled capture CI case, independently of browser acceptance.
It transfers the exact scheduler-published bytes to a separate private scratch
root before the original vault copy is removed. After the worker and
reconciliation finish, the two named disposable source/control databases
refuse connections, including to their owners. The offline archive utility
verifies and previews the transferred bytes against a newer synthetic owner
composition, then imports into a fresh PostgreSQL database and Local Storage
root. The canonical acknowledged migration runner applies only the two new
steps, checks historical journal timestamps and no-op replay, and checks
database-referenced bytes against the restored objects. A later source
row and file must be absent from the restored copy and preserved at the
source. The durable original publication must still match after the control
database is reopened. The focused workflow requires a separate redacted
cold-restore receipt. [Roundtrip 52116387575](https://github.com/RusTokRs/RusTok/actions/runs/52116387575) on `88e5dbb` passed all 29 exact invocations and scoped formatting. [Roundtrip 52117187064](https://github.com/RusTokRs/RusTok/actions/runs/52117187064) on `e9efc3c` repeated this successful cold restore within all 30 exact invocations. The redacted receipts confirm the exact publication digest, original vault copy absent, source/control connection refusal, 2 captured and 4 restored journal rows, 2 independently verified Storage objects, unchanged source data and publication, later row and file excluded, and no-op migration replay. [First evidence](https://github.com/RusTokRs/RusTok/actions/runs/52116387575/artifacts/17978723584), [repeat evidence](https://github.com/RusTokRs/RusTok/actions/runs/52117187064/artifacts/17978893873). No remote replication, production database shutdown, installed release compatibility or serving authority is inferred.


Manage-only connected schedule increment: the portable schedule port, owner
implementation and mounted GraphQL query/mutation now expose configuration
and opaque enrolled vault identifiers, no mount paths or credentials.
An operator-supplied request UUID and observed revision bind the same
immutable schedule transaction; the actor is resolved from trusted Manage
scope. The enabled first due time must be future according to the database
clock. Exact same-actor replay returns the historical receipt; stale
revision, changed request/actor or unenrolled vault cannot change state.
An unavailable result is uncertain, not a retry with a new UUID. The API
never claims a slot or triggers capture; it preserves existing claim and
catalog state. CI checks owner scope before configuration, real PostgreSQL
mutation/denial/concurrent CAS/replay and actual compiled Core mounting.
[Roundtrip 52117187064](https://github.com/RusTokRs/RusTok/actions/runs/52117187064) on `e9efc3c` passed all 30 exact invocations including the real PostgreSQL `operator_graphql_changes_only_reviewed_schedule_revision` case and scoped formatting; [Workflow Quality 52117187083](https://github.com/RusTokRs/RusTok/actions/runs/52117187083) passed. [Core 52117187104](https://github.com/RusTokRs/RusTok/actions/runs/52117187104) passed both jobs and six exact invocations including the Manage scope guard and actual compiled Core mounting/denial. Deployment/capture/restore authority stays separate.

Both interactive Admin implementations now provide the separate Manage-only
schedule editor below the primary shared-grid backup catalog. Existing
platform Card, Button, Label, Checkbox, Input and Select controls and
localized EN/RU messages are reused. Next uses the shared GraphQL gateway;
Leptos CSR uses the canonical documents and hydrated native calls use the
same owner schedule port. Settings require an explicit read before editing.
UTC first due time and bounded interval are validated by the model and owner;
only enrolled vault IDs can be selected. A synchronous session-scoped lease
retains exact request UUID/payload on an uncertain result; retry uses only
those bytes, and discard after reviewing a fresh current configuration does
not undo a possible earlier commit. Every mutation response requires exact
revision/identity/fields and false execution flags, followed by a fresh
settings and catalog read. Denial and unavailable settings do not expose
editing controls. A changed authenticated session discards the prior UI
state. Owner transport/model/native denial and portable graph/host type
checks are targeted in CI. Actual Manage browser interaction and mounted native acceptance are verified below. Scriptless standalone, hydrated browser, connected CLI and manual Create acceptance, retention actions and restore workflow remain open. No serving authority.

The next browser acceptance extends the verified catalog profile without
replacing its two existing cases. Two private fixture vaults are enrolled
without storing archive copies; a separate Manage credential (different
actor from Read) is configured only in test ingress. The Leptos CSR case
creates one future enabled schedule, and the external Next case edits it
to a disabled revision and switches the vault. In each real UI, tenant-only
and Read settings requests must be denied; revoking Manage before submit
must refuse the real mutation. The harness executes an admitted mutation
against the actual server and discards only its response, then the UI must
display uncertainty, re-observe current settings and replay the exact same
UUID/payload with the same receipt. The mounted native Leptos functions
are separately exercised for deny/allow and exact replay using the actual
tenant session; CSR is not hydrated-browser verification. The independent
PostgreSQL ledger must contain precisely two revisions bound to the Manage
actor, no claims/publications/archive copies, and the physical catalog must
be byte-identical. CI retains only redacted outcome evidence, no credentials,
archives, screenshots or traces. Four real Chromium scenarios are required;
the evidence is recorded below. No worker or real deployment is run.

Manual create-now foundation: a separately initialized append-only request
ledger records one exact operator/request/vault intent with five-minute
database-clock admission lifetime and no artificial schedule revision. A
second distinct unclaimed intent is rejected; exact retries preserve the
original acceptance and deadline. Explicit cancellation and durable expiry
resolution are separate immutable records; the shared installation-wide
schedule lock serializes them. The exact status is readable by the standalone
control CLI; trusted pending observation reconciles elapsed requests without
executing them. The focused CI test uses actual independent PostgreSQL, two
competing connections, reopen/status, same-actor replay, unknown vault and
changed actor refusal, cancellation and a SQL-seeded historical expiry
fixture; it asserts unchanged schedule, outstanding claim and catalog.
The exact manual request PostgreSQL case passed in [Roundtrip 52122986120](https://github.com/RusTokRs/RusTok/actions/runs/52122986120) on `777ea31` and repeated in [Roundtrip 52124718130](https://github.com/RusTokRs/RusTok/actions/runs/52124718130) on `f290ef9`; both jobs completed successfully. [Core 52122986039](https://github.com/RusTokRs/RusTok/actions/runs/52122986039) passed both jobs. No connected Create button or write endpoint is exposed
yet; the independent worker acceptance is now verified below. The worker now atomically consumes a manual intent under
the shared claim gate, preserves distinct manual origin, and uses the existing
physical capture/fence/writer reconciliation/publication path. No fake
scheduled firing or duplicate archive implementation.

Owner schedule client evidence on `aa887ae`:
[Admin 52120431685](https://github.com/RusTokRs/RusTok/actions/runs/52120431685)
passed both owner jobs (eight exact Leptos/portable invocations, CSR/hydrate
WASM and scoped formatting; four Next owner API/model invocations, grid render,
host typecheck/lint). [Roundtrip 52120431544](https://github.com/RusTokRs/RusTok/actions/runs/52120431544)
passed all 30 exact invocations and [Core 52120431644](https://github.com/RusTokRs/RusTok/actions/runs/52120431644)
passed both jobs. Actual schedule browser mutation scenarios are verified at the later revision below.
The unrelated global UI table-host source verifier reported Channel's adapter
dependency declaration, not a Backup owner failure.

Unified capture origin increment: an explicit additive independent claim
schema upgrade refuses an outstanding capture, retains all historical
scheduled rows, and admits a manual origin only with an existing request
and its exact vault, null schedule revision/due slot. Both origins use
the same advisory lock and unresolved-claim gate. Claim replay returns
Existing by exact attempt/worker/origin, without reacquisition; a manual
request cannot be claimed twice, cancelled or expired after acquisition.
The current worker prioritizes an unexpired explicit manual request when
idle; only its independently pinned matching vault is allowed. It calls the
same actual capture, drain/resume, database fence, archive verification and
publication path; it does not edit the repeating schedule. The control
status reports manual pending/claimed/published/abandoned separately.
The focused CI now races real manual/scheduled claims, checks exclusion and
slot retention, then runs the actual standalone worker with a disabled
schedule and a new manual request. It requires a verified archive, restored
PostgreSQL later row and 3 Storage objects, unchanged disabled schedule,
exact replay without second capture, original Docker writer state resumed
and redacted manual evidence. These are disposable fixtures only. [Roundtrip 52124718130](https://github.com/RusTokRs/RusTok/actions/runs/52124718130) on `f290ef9` passed all 32 exact invocations and scoped formatting, including the actual manual capture and restore, all three object hashes, resumed writers, unchanged disabled schedule and no second claim. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52124718130/artifacts/17984040305). [Core 52124718080](https://github.com/RusTokRs/RusTok/actions/runs/52124718080) passed both jobs. Connected Manage request/creation UI remains next.

Browser schedule acceptance: [Admin 52121744273](https://github.com/RusTokRs/RusTok/actions/runs/52121744273)
passed both owner jobs and both catalog scenarios, but the Leptos schedule
test subscribed to the automatic settings re-observation after a denied
mutation before switching to Manage. That real Read response was correctly
denied; Next then observed revision zero because Leptos never created revision
one. The harness now requires both denied responses, waits for the editor
lease to release, and observes a fresh explicit Manage request. The exact
mutation/receipt and independent two-revision ledger checks remain unchanged.
[Admin 52130190518](https://github.com/RusTokRs/RusTok/actions/runs/52130190518)
on `6c4509e` passed both owner jobs, both catalog scenarios and the entire
Leptos schedule scenario (including native replay). The Next scenario
committed revision 2 and lost its response as intended, but the exact raw
receipt assertion omitted the type metadata inserted by the shared Apollo
client. The browser fixture now expects the exact schema type names in
Next's receipt and its nested configuration, including the final settings
observation; business fields and complete replay equality remain mandatory.
[Admin 52137531707](https://github.com/RusTokRs/RusTok/actions/runs/52137531707) on `bf425bd` passed all three jobs and all four real Chromium cases (44.7 seconds). Both clients traversed 26 catalog rows, denied tenant/Read schedule management, committed one exact revision after Manage admission, observed the lost response and repeated only its original request UUID/payload. The mounted native Leptos settings/change routes independently denied unauthorized requests and replayed the exact admitted revision. The separate PostgreSQL ledger contained exactly two Manage-attributed revisions with distinct request IDs, the reviewed UTC times, intervals and vaults, final disabled state, zero claims/publications/copies and an unchanged catalog. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52137531707/artifacts/17989042937). Hydrated/scriptless standalone browser acceptance and production credential provisioning are not inferred.

[Roundtrip 52137531714](https://github.com/RusTokRs/RusTok/actions/runs/52137531714) repeated all 32 exact invocations and scoped formatting, including the actual manual capture/restore with three objects, disabled schedule unchanged and no second claim. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52137531714/artifacts/17987728605).

Connected manual capture admission: the portable Manage-only owner port and
four module-owned GraphQL operations expose the configured manual vault,
exact request, exact status and cancellation. The serving process must
explicitly opt in with its opaque manual vault UUID matching the independently
deployed worker; both enrollment and manual claim schema are checked, with
schema admission rechecked under the same capture lock. No source/worker/actor
input, no schedule selection or revision, no inferred worker liveness and no
execution/restore authority. Status/cancellation remain available when new
admission is disabled. The existing immutable lifetime and exact actor replay
are preserved. API output differentiates pending from claimed and published,
with a digest only after actual publication. Targeted Core checks scope
before configuration, real mounted GraphQL denial, real control PostgreSQL
pre-schema refusal, unknown/changed IDs and vault refusal, same request replay,
cancellation, claim/abandonment status and refusal to cancel a claimed request,
and observation of the actual independently published archive after physical
capture. That physical fixture now submits through the connected Manage port, then invokes the real independent worker and re-observes its published digest. Evidence pending; both shared-grid Admin Create actions and connected
CLI remain subsequent work, not production execution authority.

Connected manual UI increment: the existing Leptos and Next shared-grid
workspaces retain their catalog/table implementation and add a separate
manual panel using existing Card, Button, Input and Label. Both decode and
validate exact request identity, configured destination, lossless five-minute
lifetime, permitted claim/terminal state, archive digest and false
capture/restore authority. The view model prevents a new ID for an uncertain
request, retains exact retry until status settles, removes stale unauthorized
observations, and permits cancellation only after explicit pending status.
A published status refreshes the catalog; the request ID may be copied for
explicit lookup across reloads. No credential storage, automatic mutation
retry or claim authority. Both owner transports and native mounted functions
are covered by targeted tests. The six-case actual Chromium fixture retains
both catalog and both schedule cases, and adds two real manual admission/
lost-response exact replay/status/cancel cases with a disposable opted-in
destination; no worker runs there. It requires exactly two distinct
Manage-attributed manual intents and cancellations, no claims/publications/copies,
unchanged schedule and catalog, and separate native replay/permission refusal.
The physical worker capture/restore remains a separate CI profile.
[Admin 52153762356](https://github.com/RusTokRs/RusTok/actions/runs/52153762356)
on `5c3f788` passed all three jobs and six actual Chromium cases (55.6 s);
the final independent ledger and byte-identical catalog checks passed.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52153762356/artifacts/17995354341).
Production deployment, hydrated/scriptless parity and restore/retention actions remain open.

Connected CLI increment: the stock explicit-target Backup provider now exposes
manual-settings/create/status/cancel and schedule-settings/schedule-set,
in addition to the bounded overview. A creation/edit UUID is supplied before
dispatch and must be retained; no generated identity is lost with a response.
The parser refuses unknown, physical, actor, tenant and worker inputs before
reading credentials. The single connected client uses the canonical GraphQL
documents and strict portable decoders with numeric-loopback HTTP or HTTPS,
no proxy, redirect or transport retry, bounded response and redacted typed
errors. The stock subprocess fixture uses an unusable local runtime/DB,
checks actual Manage and Read credentials, a real admitted create with its
response discarded and exact replay, schedule revision CAS and historical
receipt, exact status and cancellation, and observes the actual worker
published digest with new admission disabled.
[Roundtrip 52155270763](https://github.com/RusTokRs/RusTok/actions/runs/52155270763)
on `52082f7` passed all 38 exact targeted invocations and scoped formatting;
[Core 52155270702](https://github.com/RusTokRs/RusTok/actions/runs/52155270702)
passed both jobs. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52155270763/artifacts/17993814995).

The preceding connected backend proof is verified: [Roundtrip 52151303571](https://github.com/RusTokRs/RusTok/actions/runs/52151303571)
on `db022b3` passed all 35 exact invocations and scoped formatting, including
pre-upgrade refusal, Manage intent/status/cancel, and actual connected
request -> independent worker -> published digest -> isolated PostgreSQL and
three-object restore. The schedule was disabled and unchanged, original
writers resumed, and replay did not claim twice.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52151303571/artifacts/17993541370).


Restore preflight foundation: the verified archive adapter derives the
immutable diagnostic owner passport and catalog facts in the same verified
stream and inserts both in one transaction. It retains module identifiers,
source declaration/optional registry versions, default and always-on
markers, composition and exact journal digests and journal count, without
copying paths, credentials or data. The standalone exact digest lookup
refuses historical rows without a passport; explicit additive schema
installation and re-registration of verified original bytes preserve the
original registration timestamp. The worker and manual admission refuse
missing passport schema before claims or new intent. CI extends existing
historical registration and scheduled/manual physical fixtures, including
rollback on missing schema, old row backfill, exact replay and immutability.
[Roundtrip 52159511373](https://github.com/RusTokRs/RusTok/actions/runs/52159511373)
on `83468a9` passed 38 exact invocations and scoped formatting, including
historical re-registration, scheduled and manual physical passport comparison.
[Core 52159511386](https://github.com/RusTokRs/RusTok/actions/runs/52159511386)
passed both jobs. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52159511373/artifacts/17995769840).

The connected read-only `backupRestoreReview` uses trusted request-native
registry evidence, never a caller list or tenant activation. It yields the
sorted union of archived and registered owners, distinguishes absent
always-on/optional and additional owners, and compares only actual archived
registry-version evidence to the registered version. An unknown version
is not inferred from a manifest requirement. The owner and portable strict
decoder share consistency validation. The existing real PostgreSQL
operator-read fixture checks missing optional, missing always-on, extra,
changed/equal versions, unknown version decoding, exact digest, host scope
denial, missing passport/registry, no changes to catalog or schedule, and
native/GraphQL parity; mounted Core guard includes this new query.
[Roundtrip 52162413945](https://github.com/RusTokRs/RusTok/actions/runs/52162413945) on `93c366a` passed all 38 exact targeted invocations and scoped formatting, including the real operator registry review. The first run's fixture expected the wrong internal error code; the canonical error code assertion was corrected without weakening the refusal. [Core 52161648185](https://github.com/RusTokRs/RusTok/actions/runs/52161648185) passed both jobs, including the actual mounted guard. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52162413945/artifacts/17997865363).
[Admin regression 52161648212](https://github.com/RusTokRs/RusTok/actions/runs/52161648212) on `e97d3f7` passed both owner jobs and all six existing Chromium catalog, schedule and manual scenarios (1.3 minutes); the new review field has not yet been connected to the clients. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52161648212/artifacts/18000325644).
Connected CLI targeted acceptance and both Admin displays, target
installed-release/migration evidence, explicit optional exclusion and
restore execution remain separate open boundaries. No cutover authority.


The stock CLI review command takes the explicit endpoint and exact selected
archive SHA-256 only, uses the existing authenticated no-redirect/no-retry
HTTP client and canonical portable review decoder, maps missing archive/
passport to distinct typed errors, and prints the read-only owner report.
No caller composition, force, path or tenant parameters. The real stock
subprocess fixture extends the existing read test with native parity,
missing/extra owners, malformed digest before credentials, denial, missing
passport/archive, redirect refusal and forged success-response rejection.
[Roundtrip 52228747667](https://github.com/RusTokRs/RusTok/actions/runs/52228747667) on `8e506f9` passed all 38 exact targeted invocations and scoped formatting, including stock CLI native parity, distinct missing archive/passport errors, redirect and malformed-response refusal without output. [Core 52228747895](https://github.com/RusTokRs/RusTok/actions/runs/52228747895) passed both jobs. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52228747667/artifacts/18024480135).
Both shared-grid Admin clients and actual signed
migration/exclusion admission remain open.

Connected Admin review increment: selecting the exact catalog digest opens
the same read-only module comparison in both shared-grid Admin clients. A
typed `archive_sha256` route selector restores only the diagnostic selection,
not privileged results; changing the digest closes the old result, and page
navigation/refresh closes the review. The native mounted adapter obtains the
trusted ModuleRegistry from the server-function context only after host Read
admission; CSR and Next submit the canonical GraphQL document. Results
distinguish absent always-on/optional, additional registered owners, unknown
archived versions and actual version differences. Neither client provides a
restore action based on this diagnostic. Existing targeted browser scenarios
now check actual host denial/allowed comparison, exact query selection and
native mounted parity; the existing Next wire test checks contradictory
responses and typed error mapping. CI pending; migration-chain and explicit
partial/full restore admission remain subsequent work.


[Admin 52237018924](https://github.com/RusTokRs/RusTok/actions/runs/52237018924)
on `f79e730` passed the Next package wire, grid, typecheck and lint checks;
the exact Leptos owner and portable checks and CSR/hydrate check-only builds
also passed. Actual Core SSR and embedded CSR code generation failed on the
concrete shared review grid's nested async view layout (Rust query depth).
The review-grid view is now erased at its own boundary, with the same
bounded compiler recursion limit already used by other native Admin crates.
The existing exact SSR grid fixture exercises the real review table and
localized missing-owner row. No widget, authorization or review semantics
changed. [Roundtrip 52237018906](https://github.com/RusTokRs/RusTok/actions/runs/52237018906)
passed the existing targeted owner checks; I18n and repository rules passed.
Repeat full Core Admin code generation and targeted Chromium evidence remain
pending. The workspace-wide formatting failure was confined to concurrent
Forum/Distribution changes, outside this increment.

Pre-import migration-history review: the standalone archive CLI now derives
a bounded checksum-bound history candidate against the exact selected archive
and target manifest, exported inventory and owner source evidence before
database creation. Full versus named partial exclusions use the same import
policy and the later receipt-bound phase uses the same derivation. The
linked migration owner exposes a separate read-only command that rechecks
the requested archive/target identities, actual inventory digest, captured
contributors, canonical prerequisites and exact pending step order using
the existing restored planner. No database identity is invented and all
execution/restore/serving flags stay false. The existing disposable
forward-roundtrip extends full and partial review before database creation,
wrong digest/mode/target/steps/authority refusal, preserved omitted owner
history, newly unmet dependency refusal and exact later prepared-phase
parity. Standard scope change, independently signed installed release
admission and connected operator review/execution remain separate. [Roundtrip 52242961796](https://github.com/RusTokRs/RusTok/actions/runs/52242961796) on `220a5fe` passed all 38 exact targeted invocations and scoped formatting, including the real isolated PostgreSQL forward-roundtrip: full/named partial history review before import, preserved omitted-owner history, selected identity/ordered step/dependency refusal and equality to the later receipt-bound phase. The stock migration binary compiled; this profile exercises the linked planner and archive command, not a separate invocation of the new stock migration CLI subcommand. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52242961796/artifacts/18027939630).
Repository rules passed; global formatting reported only unrelated Forum/Distribution files. Signed installed target and connected operator admission are still pending.

Signed target history review increment: the existing exact archive history
candidate now retains the complete actual observed target module roster and
rejects contradictory exclusions, missing target migration contributors and
a registry classification inconsistent with the reviewed declaration.
The explicit-target Installer CLI optionally joins the candidate, separately
selected archive/manifest/acknowledgement, signed release receipt and actual
linked registry/inventory in one read-only observation. The signed composition
and inventory are checked first; the candidate roster must match every linked
module including owners without migrations. The same canonical restored
planner checks captured journal and pending steps. The exact selected raw
manifest digest is not conflated with the signed host composition hash.
No candidate self-signature, current operator authorization, source
provenance, import, execution or serving is claimed. Targeted fixtures
exercise actual signed linked Core receipt, altered/omitted non-migrating
Cache and exact selector refusal, plus the real offline full/partial
PostgreSQL history review. Core currently links Flex schema contributor
migrations even when Flex is not registered as a native module; this
separate composition/data-owner mismatch is surfaced, not bypassed, and
requires an independently admitted schema-only ownership or corrected
composition contract before history review can succeed on that target.
CI evidence pending.

[Admin 52242041625](https://github.com/RusTokRs/RusTok/actions/runs/52242041625)
on `51cd58a` passed both exact owner jobs, including actual Core SSR code
generation, and five of six real Chromium cases. Embedded Leptos CSR review
and separately mounted native authority/roster parity passed, as did both
schedule and manual cases. The external Next review returned an admitted
report and rendered its complete-membership message; the test incorrectly
looked for a named table rather than the shared DataTableStatic's named
scrollable region containing its semantic table. The targeted browser
locator now follows the existing widget contract and additionally checks
the exact ordered module slugs from the actual API in both clients.
No widget, transport, result, or authority contract is changed.

[Admin 52249435701](https://github.com/RusTokRs/RusTok/actions/runs/52249435701) on `5ec5363` passed both exact owner jobs (including actual compiled Core SSR registration) and all six real Chromium scenarios (54.5 s). Both existing shared grids displayed the exact ordered archive module comparison; the mounted native review, host permission refusal, URL/cursor selection, schedule and manual request replay/cancellation passed. The independent PostgreSQL assertions verified 26 unchanged archives, two schedule revisions, two manual requests, and no claims or publications. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52249435701/artifacts/18034825253).

Shared-schema contributor increment: existing reduced Core intentionally
includes Flex's attached/historical schema even without `mod-flex`. The
canonical migration composition now explicitly declares this shared-schema
contributor and includes the declaration in the signed export digest; no
SQL, applied migration owner/name/order, runtime registration or feature
selection changes. The archive evidence retains the contributor roster and
the declaration, and the target review distinguishes registered modules,
source historical shared-schema history and actual target shared-schema
contributors. Historical archives lacking the declaration are accounted
for only by explicit reviewed target declaration plus identical applied
contributor/fingerprint history. The linked migration owner independently
derives and compares the exact absent-but-declared roster; unexplained
contributors and schema-only optional exceptions fail closed. The existing
signed Installer fixture now requires success on its real Core composition
with explicit Flex schema and refusal of altered/invented/excluded schema
rosters, while the physical roundtrip additionally captures a historical
archive without standalone shared-schema module, requires explicit target
declaration, rejects unexplained/forged contributor before database
creation, imports a fresh target and migrates and verifies retained rows,
journal and object. Targeted CI passed as recorded below. Removing a previously registered
optional module while retaining its active shared schema is still a
separate policy decision; no serving or current restore authority.

[Installer CLI 52247636690](https://github.com/RusTokRs/RusTok/actions/runs/52247636690)
on `148fe8d` passed 16 exact targeted invocations, stock Core CLI base
signed target and status dispatch, disposable PostgreSQL and scoped
formatting. The combined target test verified exact signed target
membership refusal for a substituted/omitted Cache and correctly refused
the then-undeclared Flex contributor. The shared-schema increment above
replaces that conservative refusal only with an explicit canonical migration
owner declaration, which still requires fresh targeted verification.
[Roundtrip 52247636666](https://github.com/RusTokRs/RusTok/actions/runs/52247636666)
on `148fe8d` also passed all 38 exact targeted invocations and scoped
formatting, including the complete/partial roster and missing-contributor
checks, actual forward restore, and connected capture/regression paths.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52247636666/artifacts/18031807905).
Global formatting remained confined to concurrent Forum/Distribution files.

[Roundtrip 52251676681](https://github.com/RusTokRs/RusTok/actions/runs/52251676681) on `f5edd6a` passed all 38 exact targeted invocations and scoped formatting. The historical schema-only fixture verified fresh isolated import and two forward steps, preserved original rows, journal timestamps and object hash, and refused unexplained or forged contributors before database creation. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52251676681/artifacts/18031924272).
[Installer CLI 52251676752](https://github.com/RusTokRs/RusTok/actions/runs/52251676752) on `f5edd6a` passed all 16 exact invocations, including the actual linked Core signed history review with Flex schema-only, contradictory roster and named exclusion refusal, stock base inspection/status dispatch against disposable PostgreSQL, and scoped formatting. The combined review was exercised by the linked owner test, not a standalone stock combined-command invocation.
Global formatting 52251676759 reported only concurrent Forum/Distribution paths; no Backup or Installer formatting failures. Connected restore admission and changed Standard binding pre-import remain open.

Changed Standard pre-import increment: the exact history request now binds
both installation declarations. Explicit full/named-partial scope modes in
the archive CLI reuse the existing receipt-bound derivation and the linked
migration and independently signed Installer target reviews recompute the
declarations before invoking the canonical scope planner. Historical marker
retained, fresh-only target marker deferred, only data steps pending; no DB
connection or authority. The physical forward test captures a second
synthetic-owner source database whose original marker was actually committed
by fresh StepRunner execution, reviews scoped-to-scoped and scoped-to-unmarked
before destination creation, tests named partial and wrong mode/forged
marker/step refusal, and compares unmarked-to-scoped review with later
receipt-bound scope request. The signed Installer owner test uses actual
linked Core with a synthetic predecessor and one real pending leaf step;
this does not prove real stock-to-stock capture or standalone combined CLI
execution. Targeted CI passed.

[Roundtrip 52307134424](https://github.com/RusTokRs/RusTok/actions/runs/52307134424) on `34c0707` passed all 38 exact targeted invocations and scoped formatting. The disposable PostgreSQL fixture captured the original scope marker through the real fresh StepRunner; archive pre-import review preserved that row and timestamp, deferred the new marker, derived two pending data steps, checked named partial and wrong-mode/forged binding/steps refusal, and matched the later receipt-bound unmarked-to-scoped plan without creating a database during review. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52307134424/artifacts/18055553434).
[Installer CLI 52307134350](https://github.com/RusTokRs/RusTok/actions/runs/52307134350) on `34c0707` passed all 16 exact targeted invocations, including the separately signed actual linked Core review against a synthetic predecessor marker and an actual pending migration, exact old/deferred markers, rehashed contradiction refusal, stock base inspection/status and scoped formatting. This does not establish stock-to-stock captured source or standalone combined-command execution.
Repository Rules 52307134384 passed; global formatting 52307134387 reported only the concurrent Forum/Distribution paths. Connected current operator admission and stock-to-stock proof remain open.

Stock evidence collection increment: the linked Installer CLI now exposes
an explicit-target offline composition observation returning exact
archive-compatible registry pages and migration export bytes, digests,
shared-schema contributor roster and false authority flags. The existing
signed target inspection independently recomputes the identical registry
digest; unexplained migration owners, empty native registry and unsupported
profiles refuse. Canonical export serialization is shared with the migration
owner. The existing targeted Installer test exercises the actual linked Core
observer, repeated byte equality, stock signed target parity, and the real
archive identity reader as a test-only dependency. It deliberately uses a
fixture journal and does not pretend to authenticate the source or restore
from two actual stock distributions. Targeted CI passed.

[Installer CLI 52372034585](https://github.com/RusTokRs/RusTok/actions/runs/52372034585) on `27c25a3` passed all 16 exact targeted invocations and scoped formatting, including actual linked Core offline observation, deterministic exact registry/plan bytes and hashes, real archive reader and migration-name preview, signed target parity, empty registry and unsupported-option refusal, explicit-target descriptor, and stock signed base CLI dispatch. The observed journal is a fixture, not a physical stock capture; standalone observer and combined-command subprocess evidence remain separate.
[Roundtrip 52372034691](https://github.com/RusTokRs/RusTok/actions/runs/52372034691) on `27c25a3` passed all 38 exact targeted invocations and scoped formatting, including actual isolated PostgreSQL and Local Storage forward/retry/partial regressions and stock migration exporter/review. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52372034691/artifacts/18085060075).
Repository Rules 52372034679 passed; global formatting 52372034717 reported only concurrent Forum/Distribution paths.

Local source binding increment: `xtask migrations bind-observed-inventory`
runs the selected Standard CLI offline, validates the registry/inventory
bytes, observes the adjacent Cargo dep-info and checks the exact Git checkout
before and after fingerprinting, comparing the compiler-observed tracked
files byte-for-byte and by mode with Git. Every migration requires a unique
observed local Rust source and checked links. The feature-derived Standard marker
implementation is isolated from unrelated composition sources; its name,
execution and order are unchanged. The report is compatible with the
archive's existing local-source reader, retains the exact observation
strings, and has no restore/serving authority or historical compiler-read
attestation. Consolidation equivalence and signature gates are unchanged.
The focused stock acceptance script and ignored archive integration test
now prepare fresh independently compiled Core and Digital Case CLIs and
migrators, validate the actual migration journal against the Core inventory,
capture a tenant row and permanent object, review the target before import,
restore the original data and file to the independent fixture cluster and
repeat the receipt-bound review through the actual Digital Case migrator.
They require the original journal timestamps, exclusion of post-capture
changes, a retained source marker, a deferred target marker, matching
pending data steps and no serving/migration authority. The dedicated
[CI entrypoint](../../../../scripts/verify/verify-backup-stock-composition.sh)
is implemented but has not yet been scheduled or executed. Existing
Roundtrip regressions also compile the new ignored stock test. Signed
target execution, independent recovery verification and connected serving
admission remain subsequent gates.

[Roundtrip 52488953580](https://github.com/RusTokRs/RusTok/actions/runs/52488953580)
on `5bbb631` passed 38 exact targeted invocations and scoped formatting,
including physical PostgreSQL/Local Storage, owner APIs, signed isolated
migration regressions and stock Standard review. The new stock integration
test compiled but was not invoked; the dedicated profile and four exact
source-binder tests have not run. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52488953580/artifacts/18130803161).
Repository Rules 52488954052 passed; global formatting 52488953483
reported only concurrent Forum/Distribution paths.

Independent target admission increment: the durable Reviewed checkpoint
now binds one immutable operation to a physical database incarnation using
a checked unique constraint on cluster system identifier + database OID.
The exact retry remains stable; distinct requests cannot take over the
same target, including Verified. An existing independently provisioned
ledger requires explicit pre-claim upgrade, checking and refusing duplicate
history before adding the constraint. Missing, invalid or substituted
constraint refuses recovery writes and status; the read also requires its
Reviewed digest to equal the immutable request. Extend the existing exact
real PostgreSQL operation ledger test to compete between different
operation/actor/archive identities, reject a renamed alias and terminal
takeover, prove a different real target can be claimed, exercise clean
history upgrade and ambiguous-history refusal in a second disposable
control database through the actual confirmed control CLI, and verify
retained timestamps, raw uniqueness and contradictory Reviewed evidence
refusal. No connected current
operator grant, execution permit issuer, target deployment or cutover.
[Roundtrip 52493096523](https://github.com/RusTokRs/RusTok/actions/runs/52493096523) on `4e5bbe2` passed 38 exact invocations and scoped formatting. The exact independent ledger test raced distinct operation IDs on real target OIDs, refused alias and terminal takeover, verified direct unique violation and contradictory Reviewed history refusal, ran the confirmed upgrade CLI against a second independent disposable control database, preserved the original checkpoint and refused duplicate historical claims. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52493096523/artifacts/18134626388).
[Core 52493096131](https://github.com/RusTokRs/RusTok/actions/runs/52493096131) passed all seven exact invocations and the portable read-port graph. Repository Rules 52493096136 passed; global formatting 52493096127 reported only unrelated Forum/Distribution paths. No stock-to-stock scenario, connected issuer, production restore or cutover was executed.


Recovery checkpoint history is now checked by one bounded owner reader for
both status and all append/retry paths. The same row lock protects the
predecessor and immutable operation binding; only the atomic newly reserved
claim may have an empty prefix. A previously persisted claim with no
Reviewed checkpoint or a contradictory Reviewed digest cannot be repaired
by replay, or advanced by a matching Migrated digest. The existing exact
PostgreSQL ledger fixture now exercises both cases in the separate
disposable control database and checks that no extra checkpoints appear,
while the original valid operation and timestamp remain unchanged.
[Roundtrip 52506794748](https://github.com/RusTokRs/RusTok/actions/runs/52506794748) on `d6bd956` passed all 38 exact targeted invocations and scoped formatting. The independent disposable PostgreSQL control fixture refused the orphan claim and the contradictory Reviewed history on status, replay and advancement even with an exact Migrated digest, preserved checkpoint counts and the original valid operation. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52506794748/artifacts/18139326574). [Core 52506794905](https://github.com/RusTokRs/RusTok/actions/runs/52506794905) passed seven exact invocations and the portable dependency boundary; repository rules and global Rust formatting also passed.
This is not connected operator admission, independent rollback evidence,
or cutover authority.


Connected recovery status is source-wired as an independent exact UUID
Read/Manage lookup via the owner portable port, mounted Core GraphQL query
and stock CLI. It reuses the validated independent ledger history instead
of deriving progress from the restored database or reporting a worker's
liveness. Source and target identities, actor and connection information
are not projected. The existing targeted guard and real PostgreSQL read
fixtures check the earlier retention fixture's stable recovery ID, native
and GraphQL parity, all three checkpoint dates/digests, tenant refusal,
nil/unknown IDs, no state mutation, and strict malformed response refusal.
The existing stock CLI fixture exercises the exact connected command,
denied credential, missing/invalid IDs and substituted/authorizing response
refusal. [Roundtrip 52552774902](https://github.com/RusTokRs/RusTok/actions/runs/52552774902) on `4497c3c` passed 38 exact targeted invocations, including real independent PostgreSQL GraphQL/native history parity and the actual stock CLI query, invalid/missing IDs, denied credentials, and forged response refusal. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52552774902/artifacts/18159755375). [Core 52552774907](https://github.com/RusTokRs/RusTok/actions/runs/52552774907) passed seven exact invocations and portable dependency boundary; [Admin 52552774900](https://github.com/RusTokRs/RusTok/actions/runs/52552774900) passed both owner jobs and all six existing Chromium regression cases (1.3 minutes), not the new recovery history view. [Redacted browser evidence](https://github.com/RusTokRs/RusTok/actions/runs/52552774900/artifacts/18162648115). Repository rules and global Rust formatting passed.
The paired Leptos/Next Admin history
view is explicitly deferred to the next UI increment and must use shared
UI components; no connected recovery execution, live health or cutover is
admitted by this observation.
