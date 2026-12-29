# rustok-backup

## Purpose

The mandatory native Core Backup module owns the installation-wide independent
recovery control ledger, archive catalog, retention review and schedule. It is
registered in the distribution irrespective of tenant or optional features.

## Responsibilities

The independent control database remains outside the application restore domain.
Backup has no application migrations. Its runtime health hook checks the pinned
existing database and initialized control schemas in a bounded read-only probe.
Absent configuration, unreachable database, wrong pin or absent schema reports
degraded without refusing platform startup. Healthy means only the diagnostic
probe succeeded, not that a scheduler is running or an archive is recoverable.
The serving module provides a host-authorized read-only operator overview
and Manage-only schedule configuration and manual request admission/status/cancellation. It does not expose archive-byte
download, capture execution, abandonment or restore endpoints.

## Entry points

The standalone control CLI and archive utility remain independent of the
application server. The connected [Backup CLI adapter](cli/README.md) uses
`rustok-cli backup overview --endpoint https://rustok.example/api/graphql
--limit 25` with a host credential from the process environment. It calls
the same GraphQL document and never opens a local database or executes a backup. The mandatory Core GraphQL root exposes
[`BackupOverview`](contracts/graphql/overview.graphql) via the
[`rustok-backup-ports`](ports/README.md) owner read contract. Host credentials
are admitted by existing trusted host ingress; ordinary tenant sessions,
including administrators, are denied. The caller cannot supply an actor,
tenant, DSN or path. Page size defaults to 25 (maximum 100), with exclusive
digest cursor; each page returns a single pinned read-only snapshot of catalog
metadata and schedule state. Byte lengths, revisions and UTC epoch seconds
are lossless decimal strings. A missing schedule is distinct from an
unavailable control store; active worker and physical archive availability
are not inferred. No capture or restore authority is returned. Connected CLI has passed targeted CI. The [Leptos Backup workspace](admin/README.md)
and [Next Backup workspace](../../../apps/next-admin/packages/backup/README.md)
use the existing shared grids and cursor pagination. They read the catalog and schedule via the independently authorized owner.
The separate schedule editor is now implemented in both interactive Admin
clients using existing UI controls and explicitly admitted Manage operations.
Both embedded CSR and external Next catalog/schedule browser profiles are verified; scriptless standalone and hydrated browser parity remain pending. Connected CLI management is verified in targeted CI.

## Connected schedule management

The portable `BackupSchedulePort` and canonical GraphQL documents
[`BackupScheduleSettings`](contracts/graphql/schedule-settings.graphql) and
[`BackupChangeSchedule`](contracts/graphql/change-schedule.graphql) require
independent host Manage authority before reading deployment configuration.
The read returns one snapshot of the current configuration and up to 100
enrolled opaque vault UUIDs, without paths or physical pins; an oversized
inventory is unavailable rather than partially displayed. Enrollment does
not establish availability. The command accepts an exact request UUID,
expected revision (zero for initialization), UTC first due epoch and interval
hours (1–168), enabled flag and enrolled vault UUID. Integers crossing the
JS boundary remain canonical decimal strings. Actor attribution is resolved
by the canonical request scope; never accept it in the input. The owner
uses the same immutable schedule transaction as the standalone CLI. Unknown
vaults and retroactive enabled schedules refuse before insertion. Same-input
same-actor retry returns the historical receipt, competing revision or
changed request/actor conflicts; re-observe settings to discover the current
configuration. A lost/failed response is not proof that no write occurred;
retry only the exact request identity. The server never calls the capture
executor; open claims are not abandoned or rewound. Both receipt and settings
explicitly deny capture/restore authority. The real owner GraphQL/native
port passed [Roundtrip 52117187064](https://github.com/RusTokRs/RusTok/actions/runs/52117187064) on `e9efc3c`; all 30 exact invocations and scoped formatting passed. [Core 52117187104](https://github.com/RusTokRs/RusTok/actions/runs/52117187104) passed both jobs (six exact invocations including the compiled Core mount and guard). Connected client forms and the stock CLI schedule-settings/schedule-set commands consume this contract. Deployment controls remain open.

[Admin 52137531707](https://github.com/RusTokRs/RusTok/actions/runs/52137531707) on `bf425bd` passed all three jobs and all four real Chromium cases (44.7 seconds). Both clients traversed 26 catalog rows, denied tenant/Read schedule management, committed one exact revision after Manage admission, observed the lost response and repeated only its original request UUID/payload. The mounted native Leptos settings/change routes independently denied unauthorized requests and replayed the exact admitted revision. The separate PostgreSQL ledger contained exactly two Manage-attributed revisions with distinct request IDs, the reviewed UTC times, intervals and vaults, final disabled state, zero claims/publications/copies and an unchanged catalog. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52137531707/artifacts/17989042937). Hydrated/scriptless standalone browser acceptance and production credential provisioning are not inferred.

## Manual capture request ledger

The create-now foundation is an explicitly initialized independent request
ledger (`rustok-backup-control init-manual-requests --confirm`). It is not a
schedule edit. The trusted owner adapter supplies immutable request and
actor UUIDs plus an enrolled vault UUID. The database clock gives a
five-minute claim-admission deadline; exact replay never renews it. At most
one unclaimed request is pending; a distinct request conflicts rather than
replaces it. A separate immutable cancellation or expiry resolution closes
the unclaimed intent; expiry reconciliation uses the shared schedule lock.
Read-only `manual-request-status --request-id <uuid>` reports the exact
intent and diagnostic state. A deadline observed as passed may precede its
durable expiry resolution; a trusted pending observation settles it under
the lock so it cannot revive. None of these operations creates, changes or
claims a schedule, starts/stops writers, captures or registers archives,
or grants execution authority. The additional explicit `init-manual-claims --confirm` upgrade requires
no outstanding capture and extends the shared physical claim ledger with a
typed manual origin bound to the exact request and vault, without a schedule
revision or due slot. Scheduled rows retain their immutable identity and
ordinary schedule-only workers on old schemas remain supported; deploy the
new executor before enabling manual claims. The standalone schedule worker
and tick use the same source/vault pins, shared exclusive capture lock,
actual PostgreSQL write fence, Docker stop/resume and archive publication
for either origin. A manual attempt may execute while the schedule is
disabled. The exact manual status includes its claim and publication digest
or abandonment; cancellation and expiry are only for unclaimed requests.
No lease takeover, duplicate capture or fabricated scheduled slot. The
overview's unresolved scheduled claim remains a schedule-only projection;
manual status is separately observable. Connected manual request admission is separately gated; concurrent claim and actual manual archive/restore evidence is verified below.

## Interactions

The compiled distribution registers Backup as Core; Modules admission protects
its membership and tenant lifecycle. Offline capture/restore uses the owner
ledger and archive utility; the serving runtime never launches the worker.
Neither the health probe nor a ledger receipt authorizes serving or cutover.

## Provision and inspect

Provision a new empty, private PostgreSQL database named
`rustok_backup_control_<identity>`, with a non-superuser dedicated owner and
no PUBLIC CONNECT, in a separately administered cluster outside all
application backup/restore domains. Use trusted deployment configuration
(verified TLS and independent backups required for production):

    export RUSTOK_BACKUP_CONTROL_DATABASE_URL=<independent-control-uri>
    export RUSTOK_BACKUP_CONTROL_DATABASE=<pinned-database-name>
    export RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER=<pinned-cluster-system-id>
    export RUSTOK_BACKUP_CONTROL_DATABASE_OID=<pinned-database-oid>
    rustok-backup-control init --confirm
    rustok-backup-control init-catalog --confirm
    rustok-backup-control init-vaults --confirm
    rustok-backup-control init-retention --confirm
    rustok-backup-control init-schedule --confirm
    rustok-backup-control init-capture-publication --confirm
    rustok-backup-control init-writer-drain --confirm
    rustok-backup-control init-writer-reconciliation --confirm
    rustok-backup-control status --operation-id <uuid>

Initialize explicitly once, never during application recovery. The ledger
compares the physical pin on every transaction and refuses the restored
target cluster. A different database in that cluster is not independent.
Production deployment authenticates the endpoint and protects the independent
control store against rollback; a physical identity is not a TLS or rollback
witness. No credentials are taken from archives or stored in ledger events.

## Operation journal

The canonical owner backend exposes the immutable operation binding, exact
reviewed request, archive, actor, target release and physical database
identity. The append-only sequence is:

1. Reviewed: exact request, recorded after the execution adapter verifies
   the signed recovery grant and before any isolated data DDL.
2. Migrated: exact terminal completion receipt digest, after the isolated
   runner commits and publishes the diagnostic receipt.
3. Verified: exact independently attested verification report digest, after
   live journal and schema recheck.

The database enforces operation and phase uniqueness, previous-phase
existence, and refusal of ordinary update/delete/truncate. Reviewed also
atomically reserves the physical isolated database incarnation (cluster
system identifier + database OID) for one immutable operation. A different
operation, archive, actor or changed target label cannot claim the same
incarnation, including after Verified. A separate recovery must provision a
new isolated database. The owner locks the immutable operation row before
appending. Reads, exact retries and all new checkpoints verify the entire
bounded, contiguous history, including the original Reviewed digest against
the immutable binding. An existing claim without its Reviewed record or
with contradictory history is refused, not silently repaired; even a
matching Migrated digest cannot advance such an operation to Verified.
Only the transaction that creates the claim can append its first Reviewed
checkpoint. The owner re-reads the persisted prefix before committing a new
checkpoint. Status never returns serving authority.
[Roundtrip 52506794748](https://github.com/RusTokRs/RusTok/actions/runs/52506794748) on `d6bd956` passed all 38 exact targeted invocations and scoped formatting. The independent disposable PostgreSQL control fixture refused the orphan claim and the contradictory Reviewed history on status, replay and advancement even with an exact Migrated digest, preserved checkpoint counts and the original valid operation. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52506794748/artifacts/18139326574). [Core 52506794905](https://github.com/RusTokRs/RusTok/actions/runs/52506794905) passed seven exact invocations and the portable dependency boundary; repository rules and global Rust formatting also passed.

The [connected recovery-status query](contracts/graphql/recovery-status.graphql)
accepts the exact operation UUID from the reviewed recovery request. Current
host Read or Manage authority is required before resolving configuration.
It returns the archive digest and the ordered recorded checkpoint phase,
digest and UTC timestamp; physical database identity, actor, paths and
credentials are not exposed. Missing operations, invalid IDs and unavailable
or contradictory histories are distinct failures. Verified is historical
evidence, not a live health check, recovery permit or serving authority.
The stock CLI exposes `backup recovery-status --endpoint <URL>
--operation-id <uuid>` through this same query. Both Admin clients' recovery
history view remains a subsequent coordinated UI increment.
[Roundtrip 52552774902](https://github.com/RusTokRs/RusTok/actions/runs/52552774902) on `4497c3c` passed 38 exact targeted invocations, including real independent PostgreSQL GraphQL/native history parity and the actual stock CLI query, invalid/missing IDs, denied credentials, and forged response refusal. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52552774902/artifacts/18159755375). [Core 52552774907](https://github.com/RusTokRs/RusTok/actions/runs/52552774907) passed seven exact invocations and portable dependency boundary; [Admin 52552774900](https://github.com/RusTokRs/RusTok/actions/runs/52552774900) passed both owner jobs and all six existing Chromium regression cases (1.3 minutes), not the new recovery history view. [Redacted browser evidence](https://github.com/RusTokRs/RusTok/actions/runs/52552774900/artifacts/18162648115). Repository rules and global Rust formatting passed.

Fresh `init --confirm` includes the exclusive claim constraint. For an
existing independently provisioned pre-claim control ledger, stop recovery
workers and explicitly run:

    rustok-backup-control init-recovery-claims --confirm

The upgrade holds the operations table while checking and creating the
unique constraint. It refuses ambiguous historical claims without changing
or discarding either operation. Wrong or missing constraint definition
refuses recovery checkpoint writes/status until explicitly reconciled;
catalog-only diagnosis remains separate. This is not a cutover, release,
or operator authorization. [Roundtrip 52493096523](https://github.com/RusTokRs/RusTok/actions/runs/52493096523) on `4e5bbe2` passed all 38 exact checks, including PostgreSQL claim contention and the confirmed non-destructive upgrade CLI; [Core 52493096131](https://github.com/RusTokRs/RusTok/actions/runs/52493096131) passed seven exact checks. Renewing an
execution permit for the same reviewed request does not overwrite review
history; a different completed receipt or subsequent verification cannot
replace an earlier checkpoint. Future reapproval needs a separate explicit
record, not a rewrite.
The journal is deliberately not a source of operator/RBAC or serving
authority. Missing/failed independent storage prevents the trusted CLI from
reporting a successful journaled stage. An interrupted data migration can
be reconciled by the exact reviewed request; no automatic cutover is emitted.

### Verification

[Run 52008424888](https://github.com/RusTokRs/RusTok/actions/runs/52008424888) on `fba4f628` passed all 21 targeted invocations and affected formatting.
Three independent PostgreSQL 16 clusters exercised actual signed recovery,
the control CLI, exact replay, conflicting concurrent writes, wrong physical
placement and immutable journal refusal. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52008424888/artifacts/17934694816).

## Archive catalog

The additive catalog is initialized explicitly in the existing independent
control database; reinitialization is refused without touching the ledger.
Using the offline archive utility with the optional typed catalog adapter:

    cargo run --locked -p rustok-backup-archive --features catalog-control -- catalog-register --archive-sha256 <expected-sha256> archive.tar
    rustok-backup-control archive --sha256 <sha256>
    rustok-backup-control archive-passport --sha256 <sha256>
    rustok-backup-control archives
    rustok-backup-control archives --after <next_after>

The complete verified tar stream is read once for registration; its SHA-256
and length are bound to manifest-derived archive format, PostgreSQL major,
composition digest, module and object counts and database payload length.
Registration compares the independently provided expected digest before any
catalog write. An exact replay returns the original record and UTC
registration time; conflicting facts for the same digest are refused.
The index is immutable and lists a bounded page of at most 100 entries in
digest order. New concurrent registrations may require a new scan. The
catalog records no path or credentials and does not guarantee the file
is still available, its provenance, actual capture time, coordinated
capture or recovery/serving authority. The archived manifest, not the
catalog, owns the exact module inventory. The independent archive passport
is a bounded diagnostic projection: sorted source module slugs, required or
extension status, declared default enablement, declared and optional archived
registry versions, exact composition and migration-journal digests and journal
row count. It is inserted atomically with the catalog facts by the verified
archive adapter; its immutable identity is the full archive SHA-256, not a
build name. The runtime never reads the archive path to obtain these facts.
The stock offline control command reads one exact passport without listing
payloads. A historical index row without its passport refuses lookup until
the original exact archive is verified and re-registered. For an existing
independent catalog, provision the additive table with
`rustok-backup-control init-catalog-passports --confirm` before starting the
worker or enabling connected manual admission. Fresh `init-catalog` creates
both tables. No old row is rewritten and no membership is guessed from a
count. All actual restores must verify archive bytes again; this projection
does not attest installed modules, migration compatibility or serving.
The passport projection passed [Roundtrip 52159511373](https://github.com/RusTokRs/RusTok/actions/runs/52159511373)
on `83468a9` (38 exact targeted invocations and scoped formatting), including
historical schema upgrade, exact verified backfill and scheduled/manual
physical archive registration. [Core 52159511386](https://github.com/RusTokRs/RusTok/actions/runs/52159511386)
passed both jobs. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52159511373/artifacts/17995769840).

### Connected restore review

The host Read/Manage-only `backupRestoreReview(archiveSha256: String!)`
reads an exact diagnostic passport and compares source owners with the
current native `ModuleRegistry` supplied by the trusted request runtime.
The sorted union identifies missing source owners (always-on or optional),
additional registered modules, source defaults and declared/observed
versions, and actual target registry versions. Only an archived registry
version is comparable to the current version; a declared requirement is
not proof of a version. Missing source evidence is explicit. Extra target
owners do not block membership; absent always-on and optional owners remain
distinct warnings, neither is automatic permission to omit. An absent
passport requires exact verified re-registration; an unavailable registry
is an error, never an empty target. The comparison does not establish an
installed signed release, target tenant enablement, migration compatibility,
available bytes, data absence, or restore/serving permission. It does not
execute the separate offline full/partial preview or replace it. The
portable port and strict GraphQL decoder reject inconsistent or redirected
responses. The stock [connected CLI](cli/README.md) now reads this report
using `backup restore-review --archive-sha256 <sha256>` and the shared strict
transport. [Roundtrip 52228747667](https://github.com/RusTokRs/RusTok/actions/runs/52228747667) on `8e506f9` passed all 38 exact targeted invocations and scoped formatting, including stock CLI native parity, distinct missing archive/passport errors, redirect and malformed-response refusal without output. [Core 52228747895](https://github.com/RusTokRs/RusTok/actions/runs/52228747895) passed both jobs. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52228747667/artifacts/18024480135).
Both Admin review displays and the independent signed target/migration preflight now have targeted evidence. Explicit connected partial admission remains pending.
[Admin 52249435701](https://github.com/RusTokRs/RusTok/actions/runs/52249435701) on `5ec5363` passed both exact owner jobs (including actual compiled Core SSR registration) and all six real Chromium scenarios (54.5 s). Both existing shared grids displayed the exact ordered archive module comparison; the mounted native review, host permission refusal, URL/cursor selection, schedule and manual request replay/cancellation passed. The independent PostgreSQL assertions verified 26 unchanged archives, two schedule revisions, two manual requests, and no claims or publications. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52249435701/artifacts/18034825253).
 [Roundtrip 52162413945](https://github.com/RusTokRs/RusTok/actions/runs/52162413945) on `93c366a` passed all 38 exact targeted invocations and scoped formatting, including the real operator registry review. The first run's fixture expected the wrong internal error code; the canonical error code assertion was corrected without weakening the refusal. [Core 52161648185](https://github.com/RusTokRs/RusTok/actions/runs/52161648185) passed both jobs, including the actual mounted guard. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52162413945/artifacts/17997865363).
[Admin regression 52161648212](https://github.com/RusTokRs/RusTok/actions/runs/52161648212) on `e97d3f7` passed both owner jobs and all six existing Chromium catalog, schedule and manual scenarios (1.3 minutes); at that historical revision the new review field was not connected to the clients. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52161648212/artifacts/18000325644). Manual holds and non-destructive retention review are available; no removal is exposed.
The optional local vault adapter can bind an exact verified physical copy.

[Run 52013775613](https://github.com/RusTokRs/RusTok/actions/runs/52013775613) on `c6999da2` passed all 21 targeted invocations and scoped formatting. The real historical archive and a valid distinct padded archive registered in the independent PostgreSQL 16 catalog. Wrong digest and truncated archive were refused before registration; exact retry, conflicting facts, bounded pagination, direct UPDATE/DELETE/TRUNCATE refusal, reconnect, and stock CLI list/lookup passed. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52013775613/artifacts/17937003583).

## Managed local vault

For the Unix offline CLI, provision an empty private dedicated directory
outside all application data and restore domains, on an independently
administered backup mount. Use a canonical absolute path and unique UUID
from trusted deployment configuration; never use restored configuration.

    export RUSTOK_BACKUP_VAULT_ROOT=<existing-private-canonical-root>
    export RUSTOK_BACKUP_VAULT_ID=<uuid>
    cargo run --locked -p rustok-backup-archive --features catalog-control -- vault-enroll --confirm
    cargo run --locked -p rustok-backup-archive --features catalog-control -- catalog-store --archive-sha256 <registered-sha256> archive.tar
    cargo run --locked -p rustok-backup-archive --features catalog-control -- catalog-verify-copy --archive-sha256 <registered-sha256>

The independently initialized control schema binds one vault UUID to the
observed host-local device/inode and one immutable record per archive digest
and vault. Enrollment requires an empty private root and refuses rebinding or
alias identities. No absolute path or credentials are stored. An archive must
already be registered. The adapter stages at most the recorded length plus
one byte, verifies the complete archive and exact catalog facts, syncs and
publishes a private content-addressed `<sha256>.tar` without replacement.
It verifies actual readback and syncs the parent before recording the copy.
An exact durable unjournaled file can be reconciled by replay. A recorded
missing or corrupt copy is never silently republished, and a preexisting
conflicting file/link is never overwritten or removed. Live verification
rereads the full file; the immutable record is historical, not availability.

This adapter requires independently trusted host and mount placement and
exclusive operator write/mount control. Device/inode is host-local, not proof
of remote replication or independent disk. No remote vault, encryption/key
management, physical retention deletion or automatic repair is implemented. Actual
copy publication, replay and refusal passed [Run 52018734407](https://github.com/RusTokRs/RusTok/actions/runs/52018734407) on `6099701a` (21 targeted invocations and scoped formatting). The real historical archive was written to the private vault, read back and compared byte-for-byte. A verified unjournaled copy was reconciled; wrong root, bad input, links, conflicting files, missing/corrupt registered copies and direct database mutations were refused. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52018734407/artifacts/17939564202).

## Holds and retention review

The separately initialized independent schema records explicit manual,
investigation or recovery-drill holds. A hold UUID is permanently bound to
one archive SHA-256, actor attribution and reason code. A release is a separate
immutable event; one release cannot clear another hold or a recovery reference.
Exact concurrent retries return the recorded state; reusing a released hold
UUID does not reactivate it. A new hold needs a new UUID.

    rustok-backup-control hold --archive-sha256 <sha256> --hold-id <uuid> --actor-id <uuid> --reason manual
    rustok-backup-control hold-status --hold-id <uuid>
    rustok-backup-control archive-holds --archive-sha256 <sha256>
    rustok-backup-control release-hold --archive-sha256 <sha256> --hold-id <uuid> --actor-id <uuid> --confirm
    rustok-backup-control retention-preview --keep-latest 7 --minimum-age-days 30

The preview is a bounded read-only page, not a persisted schedule or deletion
request. Keep at least the selected count of the newest catalog entries with
historical managed-copy records, ordered by UTC registration timestamp then
digest; catalog-only entries do not contribute to that count. Protect archives
younger than the minimum registration age (24-hour days, not source capture
dates), every active hold and every recovery journal reference, including
Verified operations pending explicit future reconciliation. Catalog-only
archives are never removal candidates. The preview uses one repeatable-read
snapshot per page and marks review candidates only; `deletion_authorized`
is always false. Live copy verification, independent authority and a future
transactional deletion fence are required before any removal. Input actor
UUIDs are attribution from a trusted offline operator, not proof of current
RBAC. No automatic retention purge is exposed. [Run 52058458408](https://github.com/RusTokRs/RusTok/actions/runs/52058458408) on `5d3a8e63` passed all 22 targeted invocations and scoped formatting. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52058458408/artifacts/17954973371). Concurrent exact holds/releases, independent references, age/count and bounded pages were verified against the disposable independent PostgreSQL.

## Durable installation-wide schedule

The schedule is kept outside the restored database. Create or edit it with
an explicit future first firing (Unix seconds UTC), an interval of 1–168
hours, a registered vault UUID and expected revision (0 on creation):

    rustok-backup-control schedule-status
    rustok-backup-control schedule-set --request-id <uuid> --actor-id <uuid> --expected-revision 0 --enabled true --first-due-epoch <utc-seconds> --interval-hours 24 --vault-id <uuid>

A disabled revision pauses future firings, not the Core module. Exact request
replay returns its original revision; stale edits and altered retries refuse.
The independent control database clock selects only the latest eligible
slot, not a burst of missed firings. Claims are serialized and immutable;
only one unresolved claim can exist across all revisions. Reconnect/retry
returns an existing claim, never a newly acquired one. Clock rollback cannot
reclaim an earlier slot. A trusted operator may record abandonment only
after independently confirming no capture is running:

    rustok-backup-control capture-abandon --claim-id <uuid> --actor-id <uuid> --confirm-no-capture-running

Abandonment never rewinds a slot or deletes data. This slice provides a typed
claim API and one-shot offline capture adapter, not a running scheduler or RBAC grant. Initialize publication schema explicitly before schedule operations. The adapter verifies the independently configured PostgreSQL source identity (distinct from the control cluster), the admitted vault and current revision; it only executes a new claim, records the exact capture start, invokes the existing archive utility, registers verified bytes, durably publishes the local vault copy and records a terminal receipt. A failed or ambiguous attempt remains unresolved; no automatic replay. Exact successful retry rechecks live copy integrity. The operator must establish and maintain the writer and mount fence and stage complete owner files before invocation.

    rustok-backup-control capture-publication --claim-id <uuid>

[Run 52067350241](https://github.com/RusTokRs/RusTok/actions/runs/52067350241) on `8989e5b3` passed all 24 exact targeted invocations and scoped formatting. The independent PostgreSQL schedule fixture verified concurrent claims, revision conflict refusal and restart replay. The one-shot fixture refused a substituted source identity, captured the actual PostgreSQL dump and staged Storage object, verified its durable vault copy and immutable publication, replayed the receipt without a second capture, refused another claim for the same slot and refused to silently recreate a missing published copy. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52067350241/artifacts/17959164923).

A second archive adapter entry point, `capture-due-local`, automatically
stages the exact pinned private Local Storage tree after acquiring a due
claim, checks for observed changes after staging and PostgreSQL capture,
and uses the same catalog and durable vault publication path. No caller
object list is required. See [archive utility](../../utils/rustok-backup-archive/README.md#automatic-local-storage-staging-for-a-due-capture)
for environment configuration and limits. Global drain, external owner
coverage and scheduler runtime are still not inferred. [Run 52071281207](https://github.com/RusTokRs/RusTok/actions/runs/52071281207) on `7f7fedd` passed all 25 exact targeted invocations and scoped formatting. Exact Local Storage staging accepted regular and zero-length files, refused wrong root, symlinks, hardlinks, hidden entries and observed same-length change; the scheduled PostgreSQL capture copied the real pinned root without a caller object list and independently matched the archived keys and bytes against that root. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52071281207/artifacts/17959974142).

The native Local Storage path additionally holds and rechecks a scoped
PostgreSQL table-write fence from before staging through database capture,
then explicitly rolls back the fence transaction. It refuses incomplete
locks or loss of the fence and never changes persistent grants. The global
process and external-writer drain is separate. [Run 52073085894](https://github.com/RusTokRs/RusTok/actions/runs/52073085894) on `deda7cbc` passed 26 exact targeted invocations and scoped formatting. The actual PostgreSQL capture held the fence; an independent writer was blocked, reads remained available, existing contention refused within the bounded wait and rollback/session exit released the locks. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52073085894/artifacts/17962150340).

The explicit managed Docker capture entry point persists a durable exact
writer roster/initial state before stopping containers, records clean
drain and resumption separately, and refuses publication/abandonment while
a drain is unresolved. Only originally running, cleanly stopped exact IDs
are restarted. The new writer-drain schema must be initialized before
schedule mutation/publication. See [managed local Docker writers](../../utils/rustok-backup-archive/README.md#explicit-managed-local-docker-writers).
Full external/fleet admission remains open. [Run 52075225629](https://github.com/RusTokRs/RusTok/actions/runs/52075225629) on `04dff628` passed all 26 exact targeted invocations and scoped formatting. The disposable Docker fixture stopped the initially running container, retained the previously created/stopped container, captured the actual PostgreSQL + Local Storage bytes and resumed only the original running writer with durable stop/resume checkpoints. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52075225629/artifacts/17962561563).

Interrupted managed writer drains now support explicit independent
reconciliation intent and observation in the control database. A claim-scoped
operation lock refuses a concurrent live adapter; independent confirmation
that the original capture/delayed commands stopped is mandatory. Exact
clean stop recovery resumes only originally running writers, and a completed
receipt permits explicit abandonment without granting successful publication.
[Run 52078878572](https://github.com/RusTokRs/RusTok/actions/runs/52078878572) on `24c87420` passed all 26 exact targeted invocations and scoped formatting. The real disposable Docker fixture interrupted after clean stop and before the drain checkpoint, refused concurrent reconciliation and premature abandonment, restored only the original running writer, retained the stopped writer, replayed the immutable observation without a second start and refused successful publication before explicit abandonment. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52078878572/artifacts/17963579697).

Independent managed schedule execution is now available through the
archive adapter's `schedule-worker` (poll loop) and `schedule-tick` (one
poll). The control database reports the latest eligible slot; idle and
blocked polls never invoke capture. The worker does not cancel active
capture on cooperative shutdown or replay a failed/ambiguous claim.
See [independent managed schedule executor](../../utils/rustok-backup-archive/README.md#independent-managed-schedule-executor).
[Run 52081093376](https://github.com/RusTokRs/RusTok/actions/runs/52081093376) on `73f3e978` passed all 26 exact targeted invocations and scoped formatting. The real standalone worker waited on the database clock, acquired the due claim, received SIGTERM while the claim was outstanding and completed archive publication and writer resumption before exiting successfully. Idle and blocked ticks accepted deliberately invalid source configuration without invoking capture. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52081093376/artifacts/17965096807).

The same exact scheduled capture CI fixture now also requires a cold restore
of its byte-identical published archive into a newer synthetic composition,
with the original vault copy absent and both disposable source and control
databases refusing connections. The new target must preserve historical
journal rows and object hashes, apply only the two reviewed new migrations,
and exclude later source data and objects. The original source and control
publication must survive unchanged. [Roundtrip 52116387575](https://github.com/RusTokRs/RusTok/actions/runs/52116387575) on `88e5dbb` passed all 29 exact invocations and scoped formatting, including the cold-restore receipt (2 captured journal rows, 4 restored rows, 2 verified objects, unchanged original publication and source, no serving authority). [Roundtrip 52117187064](https://github.com/RusTokRs/RusTok/actions/runs/52117187064) on `e9efc3c` repeated the same successful proof among all 30 exact invocations. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52117187064/artifacts/17978893873). This does not authorize serving, cutover or production recovery.

## Manual capture request and shared worker

The explicit independent `init-manual-requests --confirm` and
`init-manual-claims --confirm` schema steps enable the immutable one-shot
intent and shared claim origin. Inspect an exact request with
`rustok-backup-control manual-request-status --request-id <uuid>`.
An unclaimed request has a five-minute database-clock admission window;
exact retries do not extend it, and cancellation or expiry cannot race a
claimed capture. The worker prioritizes a pending request while idle and
uses the same pinned source/vault, writer fencing, archive publication and
reconciliation path as a scheduled firing. Manual origin never consumes a
scheduled slot or changes the repeating schedule.

[Roundtrip 52124718130](https://github.com/RusTokRs/RusTok/actions/runs/52124718130)
on `f290ef9` passed all 32 targeted invocations and scoped formatting.
The actual standalone worker created, published and independently restored a
manual archive with the schedule disabled: the later database row and three
exact Storage objects were restored; writers resumed, the schedule was
unchanged, and replay did not claim or publish again.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52124718130/artifacts/17984040305).
Connected Manage admission now exposes a separate portable port and GraphQL
operations:
- [Manual capture settings](contracts/graphql/manual-capture-settings.graphql)
  returns the single opaque, enrolled manual destination.
- [Request capture](contracts/graphql/manual-capture-request.graphql) accepts
  only request UUID and that vault UUID. Actor comes from current host Manage.
- [Capture status](contracts/graphql/manual-capture-status.graphql) returns
  exact pending/claimed/published/abandoned/cancelled/expired status (including
  the immutable archive digest only after publication).
- [Cancel capture](contracts/graphql/manual-capture-cancel.graphql) cancels
  only an unclaimed request, not a running backup.

For deployments with the verified independent manual-capable worker,
explicitly initialize the manual request/claim schemas and configure the
serving process with `RUSTOK_BACKUP_MANUAL_VAULT_ID=<uuid>`, matching the
independently configured worker's `RUSTOK_BACKUP_VAULT_ID`. Do not enable
this admission until the worker and writer/source/vault policy are deployed.
The serving process has no mount path or source credentials. The worker must
poll within the admission lifetime. Missing, malformed or unenrolled
configuration and an unupgraded schema fail closed; request vault mismatches
are invalid. The repeating schedule is not referenced for selection or edited.
The configuration is not a live-worker attestation. Status and cancellation
remain available to Manage without the admission opt-in. Exact retry retains
the original five-minute admission deadline and current state. Pending is not
success; an expired request needs a fresh deliberate request. The API never
claims, executes, abandons or restores. [Roundtrip 52151303571](https://github.com/RusTokRs/RusTok/actions/runs/52151303571)
on `db022b3` passed all 35 targeted invocations and scoped formatting. The
connected Manage port admitted the exact manual intent, the actual independent
worker published it with the repeating schedule disabled, the owner exposed
the same published SHA-256, and isolated restore recovered the later row and
three exact objects; writers resumed and no claim replay occurred.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52151303571/artifacts/17993541370).
[Core 52151303640](https://github.com/RusTokRs/RusTok/actions/runs/52151303640)
passed both jobs, including the actual mounted schema authority guard.
Both connected Admin panels expose request creation, status lookup and
unclaimed cancellation using shared UI controls and strict owner response
validation. [Admin 52153762356](https://github.com/RusTokRs/RusTok/actions/runs/52153762356)
on `5c3f788` passed both owner jobs and six actual Chromium cases (55.6 s),
including two manual admissions with response loss, exact replay and
cancellation, the native guard/replay and unchanged catalog/schedule with
zero claims or publications. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52153762356/artifacts/17995354341).
Stock connected CLI management passed [Roundtrip 52155270763](https://github.com/RusTokRs/RusTok/actions/runs/52155270763)
on `52082f7`, all 38 targeted invocations, actual admitted request with lost
response and exact replay, schedule revision, cancellation, redirect refusal
and exact published worker status. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52155270763/artifacts/17993814995).

## Known limitations / pending implementation

The CLI/connected Admin module comparison is implemented and verified in the
embedded CSR and external Next browser profile. The offline full/named-partial pre-import
history review has targeted physical PostgreSQL evidence. Signed target
history inspection now compares the exact declared roster to the real
native registry and canonical signed migration inventory without database
access (targeted CI passed). The target migration inventory now explicitly
declares shared-schema contributors such as Flex in Core; its separately
reviewed schema-only roster is not phantom runtime membership. The
historical contributor history still needs exact target/source evidence.
Unexplained contributors and named exclusions of retained shared schema
are refused.
[Roundtrip 52251676681](https://github.com/RusTokRs/RusTok/actions/runs/52251676681) on `f5edd6a` passed all 38 exact targeted invocations and scoped formatting. The historical schema-only fixture verified fresh isolated import and two forward steps, preserved original rows, journal timestamps and object hash, and refused unexplained or forged contributors before database creation. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52251676681/artifacts/18031924272).
[Installer CLI 52251676752](https://github.com/RusTokRs/RusTok/actions/runs/52251676752) on `f5edd6a` passed all 16 exact invocations, including the actual linked Core signed history review with Flex schema-only, contradictory roster and named exclusion refusal, stock base inspection/status dispatch against disposable PostgreSQL, and scoped formatting. The combined review was exercised by the linked owner test, not a standalone stock combined-command invocation.
Explicit changed-Standard pre-import diagnostic is now source-wired for
complete and named partial recovery. It binds the exact observed historical
and target declarations, preserves the historical marker, defers the new
fresh-only marker and reuses the linked canonical scope planner without
database access. Targeted CI passed.
[Roundtrip 52307134424](https://github.com/RusTokRs/RusTok/actions/runs/52307134424) on `34c0707` passed all 38 exact targeted invocations and scoped formatting. The disposable PostgreSQL fixture captured the original scope marker through the real fresh StepRunner; archive pre-import review preserved that row and timestamp, deferred the new marker, derived two pending data steps, checked named partial and wrong-mode/forged binding/steps refusal, and matched the later receipt-bound unmarked-to-scoped plan without creating a database during review. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52307134424/artifacts/18055553434).
[Installer CLI 52307134350](https://github.com/RusTokRs/RusTok/actions/runs/52307134350) on `34c0707` passed all 16 exact targeted invocations, including the separately signed actual linked Core review against a synthetic predecessor marker and an actual pending migration, exact old/deferred markers, rehashed contradiction refusal, stock base inspection/status and scoped formatting. This does not establish stock-to-stock captured source or standalone combined-command execution.
The explicit offline linked composition observer now exports exact registry
and canonical migration-plan file contents from the actual source or target
binary, without a tenant or database. Independently signed target inspection
recomputes the same registry digest. Targeted CI of the actual linked Core
observer and archive reader passed.
[Installer CLI 52372034585](https://github.com/RusTokRs/RusTok/actions/runs/52372034585) on `27c25a3` passed all 16 exact targeted invocations and scoped formatting, including actual linked Core offline observation, deterministic exact registry/plan bytes and hashes, real archive reader and migration-name preview, signed target parity, empty registry and unsupported-option refusal, explicit-target descriptor, and stock signed base CLI dispatch. The observed journal is a fixture, not a physical stock capture; standalone observer and combined-command subprocess evidence remain separate.
[Roundtrip 52372034691](https://github.com/RusTokRs/RusTok/actions/runs/52372034691) on `27c25a3` passed all 38 exact targeted invocations and scoped formatting, including actual isolated PostgreSQL and Local Storage forward/retry/partial regressions and stock migration exporter/review. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52372034691/artifacts/18085060075).
The [local Standard source binder](../../../xtask/README.md#bind-one-observed-standard-backup-composition)
now derives checked migration fingerprints from a selected actual CLI,
its Cargo dep-info and the exact committed source, including the dynamic
Standard marker. It emits local evidence only. Targeted verification on
both stock builds and physical stock-to-stock import is prepared in a
[focused acceptance script](../../../scripts/verify/verify-backup-stock-composition.sh)
but has not yet run. Signed target execution and standalone combined-command
execution remain open.
Connected signed owner admission remains pending.

Hydrated/scriptless standalone browser parity, retention/restore actions,
full writer fencing coverage and production scheduler deployment,
remote archive location/retention execution/hold authorization/operation claims, current operator authorization,
issuer revocation, authenticated endpoint and independent rollback
protection, external effect reconciliation and explicit cutover remain open.
The ledger does not currently journal every capture or ordinary restored
migration phase. See [implementation plan](docs/implementation-plan.md).
