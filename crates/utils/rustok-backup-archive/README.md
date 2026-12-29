# RusTok backup archive packing and verification

Offline prerequisite for platform restore. The verifier never extracts paths,
connects to PostgreSQL or Storage, changes a manifest, or admits traffic.

```sh
cargo run -p rustok-backup-archive -- verify platform-backup.tar
```

## Optional Backup catalog adapter

The default offline tool remains independent of the Backup control store.
With `--features catalog-control`, the explicit command
`catalog-register --archive-sha256 <expected-sha256> <archive.tar>`
verifies the complete stream, compares its expected digest, and registers
manifest-derived facts and bounded diagnostic module/journal passport atomically
through the typed [Backup owner API](../../modules/rustok-backup/README.md).
The caller supplies trusted independent control database configuration.
Existing independent catalogs require `init-catalog-passports --confirm`
and exact verified re-registration of historical archives to populate their
passport; no original archive or registration is modified. The offline
control CLI reads the diagnostic passport by exact archive SHA-256.
Catalog registration is an inventory observation, not a coordinated capture,
provenance or availability receipt, and never grants restoration or serving.
[Run 52013775613](https://github.com/RusTokRs/RusTok/actions/runs/52013775613) on `c6999da2` passed 21 targeted invocations and formatting, including real archive registration, wrong-digest and truncated-stream refusal, exact replay and the distinct valid padded stream. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52013775613/artifacts/17937003583).

The optional Unix local vault adapter also provides `vault-enroll --confirm`,
`catalog-store --archive-sha256 <sha256> <archive.tar>` and
`catalog-verify-copy --archive-sha256 <sha256>` with an explicitly enrolled,
private dedicated root. It uses the existing archive format verifier and
same-filesystem create-only publication, independent of application Storage.
See the [vault owner contract](../../modules/rustok-backup/README.md#managed-local-vault).
Actual copy roundtrip [Run 52018734407](https://github.com/RusTokRs/RusTok/actions/runs/52018734407) on `6099701a` passed 21 targeted invocations and scoped formatting. Verified create-only publication and readback, exact retry, orphan reconciliation and linked/conflicting/missing/corrupt copy refusal. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52018734407/artifacts/17939564202).

## Verification boundary

The focused [Platform Backup Roundtrip workflow](../../../.github/workflows/platform-backup-roundtrip.yml)
runs the real binary against two independently provisioned, disposable
PostgreSQL 16 clusters and a private Local Storage staging/restore tree.
It captures a quiesced synthetic source, verifies the actual archive,
restores only into new databases and a new Local Storage root, and checks
database object references against the restored byte counts and SHA-256.
A payload over 8 MiB exercises multipart import and an empty object exercises
the create-only path. It verifies an existing archive is not overwritten,
a corrupted archive and missing operator acknowledgement cannot create a
database, a non-authorized role cannot connect to the restored database,
foreign key and RLS policy metadata survive, and repeat restore builds a
distinct target. Post-capture source changes remain on the source, not in
the restored snapshot. It measures fixture capture/restore duration and
retains redacted evidence only, never the dump. This is the first physical
archive primitive verification, not an installed module profile, coordinated
writer fence, full security/grant restore, PITR, or production disaster
recovery.
[Run 51952040749](https://github.com/RusTokRs/RusTok/actions/runs/51952040749)
on `b1848448a6bf66d347c64ca783d173e58050f06d` passed all five exact
invocations and scoped formatting. Two independent PostgreSQL 16 clusters
used 16.16 client tools. The verified archive contained an actual 5,829-byte
custom-format database dump and three Local Storage objects totaling
8,388,645 bytes, with 8,400,384 archive bytes. Capture took 120 ms; isolated
PostgreSQL + Local Storage restoration took 256 ms in this disposable
fixture (not a platform RPO/RTO guarantee). Two restores had distinct database
identities, retained the same snapshot, and matched database references to
restored bytes. Existing database and archive were unchanged, corrupt input
created no database, unauthorized CONNECT was denied, foreign key and RLS
policy metadata survived, and a post-capture receipt remained exclusively
in the source. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51952040749/artifacts/17912484720).

Historical format 2 was verified in [run 51956272242](https://github.com/RusTokRs/RusTok/actions/runs/51956272242)
on `b537004860646bba92c47638341c0b1ddec1c736`: seven exact unit
invocations, one physical roundtrip, and scoped formatting passed. The
reviewed Digital Case to Content comparison reports missing Accounting,
DigiSeller Connector and Digital Key, and the target-default-disabled Flex
and Media. A target superset satisfies membership without authorizing
restore; changed declarations, unknown defaults and unresolved versions are
reported separately. Missing source composition prevents archive publication.

The real format 2 archive includes the synthetic source module inventory
without source paths or URLs. Its read-only CLI preview reports missing,
default-disabled and additional modules without creating a database. The
physical roundtrip again restored two distinct databases and matched
database references against three Local Storage objects (8,388,645 bytes),
with no post-point source row in either restore. All redacted evidence
assertions passed: archive size 8,400,896 bytes; database dump 5,829 bytes;
capture 68 ms; isolated restore 141 ms. These measurements are disposable
fixture observations, not production RPO/RTO or proof of live tenant or
installed release compatibility.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51956272242/artifacts/17915217062).

Format 3 adds a bounded, live PostgreSQL journal observation and rechecks
the exact applied rows after isolated import. The focused workflow covers
missing source journal refusal, journal validation, source build label
absence, a newer declared inventory preview, two exact restored journals,
a later source migration excluded from both restores, and a mismatched
journal claim refused after isolated import.
[Run 51961617331](https://github.com/RusTokRs/RusTok/actions/runs/51961617331)
on `3395e491ddf82336c46f2cf2ed419a93f2a08f70` passed nine exact unit
invocations, the real physical roundtrip and scoped formatting. PostgreSQL
16.16 client utilities captured an archive without a source build label.
Both independently restored databases matched the two recorded applied
migration rows exactly, including timestamps; a third migration added to
the source after capture was absent from both. The absent source journal
was refused before publication, and an internally consistent archive with
a mismatched journal claim was refused after isolated import without a
successful restore receipt. The declared newer target inventory reported an
unapplied migration without authorizing DDL or restore. The genuine archive
contained a 6,770-byte database dump and three Storage objects totaling
8,388,645 bytes; 8,402,432 archive bytes, 125 ms capture and 258 ms isolated
restore in this disposable fixture. These are not production RPO/RTO or
proof of installed owner versions, migration code digests, compatibility
or forward migration execution.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51961617331/artifacts/17917029234).

Format 3 additionally accepts optional operator-staged registry and bound
migration source evidence. The focused workflow checks complete registry
pagination, report-to-inventory binding, local source metadata digests and
the physical fixture's module-version, migration-contributor and local-source
drift preview. The fixture uses producer-shaped synthetic reports, not
authenticated runtime registry or executable provenance.
[Run 51963087598](https://github.com/RusTokRs/RusTok/actions/runs/51963087598)
on `985df3a4d3975d8f7e3a6a209022b5c5d3ae812a` passed eleven exact
unit invocations, the physical roundtrip and scoped formatting. The
producer-shaped fixture projected three registry versions and two applied
migration contributor/source records without archiving private source paths
or registry descriptions. The read-only target preview reported a changed
module version, changed migration contributor and changed local migration
source digest despite unchanged migration names. It rejected inconsistent
registry pages and mismatched inventory/source metadata. Missing evidence
remained unknown. Both real isolated PostgreSQL restores retained the exact
applied journal; the mismatched-journal import still failed, and all three
Storage objects matched the database references. The disposable archive was
8,403,456 bytes, capture took 91 ms and isolated restore 150 ms. These
synthetic observations are not an authenticated production registry, a
complete applied-code comparison or proof of installed compatibility.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51963087598/artifacts/17917867928).

The forward-restore fixture extends these primitives with the canonical
`MigrationInventory` composer and `execution::StepRunner` (neutral migration
library, test-only dependency). It creates a synthetic older owner schema
through the real runner, captures data and a permanent Storage object,
restores into the second PostgreSQL cluster, reviews a newer composition
with a new owner, executes an exact bounded forward phase, verifies the
backfill and new owner's initial state, and repeats the phase without
additional writes. An interleaved historical migration from another module
does not match the runner's complete prefix; the preview and actual runner
refuse it. A deliberately failed transactional migration rolls back before
a retry in a fresh runner.
[Run 51964442220](https://github.com/RusTokRs/RusTok/actions/runs/51964442220)
on `63de83061089eee28294749f2142c6bcbc7fe4cd` passed eleven exact unit
invocations, the physical archive roundtrip, the canonical runner forward
fixture and scoped formatting. The old database had two applied migrations
from two synthetic owners. Its restored copy on a three-owner target applied
two additional bounded steps (four recorded migrations), preserving the
original rows/timestamps, data, custom owner notes and object hash. The
backfill and extra owner initialization succeeded, an injected failure
rolled back transactional DDL/data, retry completed, and phase replay was
a no-op. Both source and recovered data remained distinct; the interleaved
history was refused by both preview and actual runner. The CI fixture does
not establish a production module's schema compatibility or authorize
serving. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51964442220/artifacts/17918816519).

The forward fixture now also checks the named partial isolated import path
with retained and empty custom-owner cases, explicit acknowledgement
binding, staged object preservation and no serving authority. The new
controls passed in [run 51966820802](https://github.com/RusTokRs/RusTok/actions/runs/51966820802)
on `26bf1484ccf8dd8ab5fb37332b4db3f7b7499cc5`: twelve exact unit
invocations, both physical fixtures and scoped formatting. Two extra
isolated partial database imports excluded Business Plus; one restored
its retained historical row and the other restored its empty table.
Both preserved the two applied migration rows and staged objects.
The exact archive/target/module acknowledgement prevented database
creation when stale or mismatched; private plan/receipt matched and
unauthorized CONNECT was refused. All preceding forward and roundtrip
checks remained green. At that revision excluded-owner migration/activation was not yet
implemented. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51966820802/artifacts/17918324676).

The restored-journal fixture additionally uses the same canonical
StepRunner in the explicit restored-only mode. It plans from actual compiled
fixture owners, preserves the excluded Business Plus row/timestamp,
executes a newly interleaved owner initialization and active backfill,
and rejects wrong owner, exclusion, target, order and captured timestamp.
Ordinary prefix execution continues to refuse the same sparse journal.
[Run 51969143925](https://github.com/RusTokRs/RusTok/actions/runs/51969143925)
on `b037b4f84e182c8b52d50e88d912da4f02dafae9` passed twelve exact unit
invocations, both physical fixtures and scoped formatting. The new isolated
phase retained the Business Plus migration row with its original timestamp
and applied two active steps (one interleaved owner initialization, one
backfill), leaving four journal rows. An injected failure in the second
step preserved the first committed step, a new session resumed the exact
pending boundary and completed-phase replay was a no-op. The wrong owner,
excluded executable owner, unmet prerequisite, database, step ordering and
changed original timestamp were refused, as was ordinary prefix execution
of the partial history. The custom data remained intact and the separate
empty-owner restore remained unchanged. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51969143925/artifacts/17919698733).
Actual authenticated phase admission and serving are not implemented.

[Run 51970685540](https://github.com/RusTokRs/RusTok/actions/runs/51970685540)
on `21967c28` passed twelve exact unit invocations, both physical fixtures,
scoped formatting and a stock `rustok-migrate` composition-base binary
`cargo check`. The actual backup CLI handoff and shared target adapter
verified exact inventory binding, modified request/acknowledgement refusal,
and explicit installation-scope marker mismatch; rollback, resume and
replay remained exact. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51970685540/artifacts/17920792793).
The executed target inventory was synthetic, not a stock cross-scope restore.

## Target recovery contract

The [Core Backup and offline restore ADR](../../../DECISIONS/2026-12-26-core-backup-and-offline-restore.md)
keeps this library and standalone CLI runnable independently of the server.
The target native Backup module is mandatory Core; it will manage schedules,
recovery inventory, retention, authorization and operation receipts via the same
typed archive implementation, with connected CLI and both Admin clients.
The independent schedule, catalog, holds and retention review backend exists. Mandatory Core registration and the bounded health diagnostic are verified; the standalone executor supports pinned Local Storage staging, scoped PostgreSQL table fencing and explicit managed Docker drain/reconciliation. Production deployment, complete external writer coverage, connected Admin surfaces and privileged action admission remain open.

The intended operator experience is install the required RusTok composition,
select a recovery point, preview the replacement, and restore its data. The
backup archive contains data, not a duplicate of the server or UI executable.
The target [module-level compatibility contract](../../../DECISIONS/2026-12-26-core-backup-and-offline-restore.md#module-level-restore-compatibility)
binds the recovery point to its capture instant, actual stable module/data
owner identities, versions and applied migrations (including shared platform
migration state), not the source build or preset. Format 3 includes the data-free source composition projection and an
observed applied PostgreSQL migration journal. The source-release label is
optional; declared module versions are descriptive. The journal establishes
recorded applied identities/timestamps, not installed module versions,
migration source code digests, owner attribution or effective tenant state.

The ordinary restore target is a fresh admitted composition with all needed
owners, possibly newer versions and extra modules. Verify the applied
journal against the target's retained owner migration chains and execute
the exact forward plan on an isolated copy. Full restore requires missing
modules to be added; present disabled modules are enablement candidates.
The [explicit partial restore ADR](../../../DECISIONS/2026-12-26-explicit-partial-backup-restore.md)
allows the operator to acknowledge named absent optional owners after
preview. It preserves any retained owner data and history, reports affected
capabilities and a partial result, and never bypasses Core, required
cross-owner dependencies, archive integrity, security or serving gates.
The standalone CLI now supports the acknowledged **isolated database import**
portion of this exception. The neutral migration library now exposes the
typed [restored journal phase](../../../DECISIONS/2026-12-26-restored-journal-migration-phase.md)
to plan/execute exact pending steps on an isolated restored target with
preserved omitted history. Recovery-owner integration and serving admission
remain target work. Initialize extra
owners through their normal migrations. Equal versions do not prove
compatibility; newer versions should support old published migration history,
but missing or divergent history, failed migration or unsupported downgrade
denies activation. The archive does not require retention of the exact
source build. Existing [release recovery and artifact retention](../../../docs/modules/module-release-rollback-plan.md#snapshots-and-restore)
remain independent; a retained compatible artifact may assist exceptional
staged upgrades, but mutable source is not execution identity.

Restore the selected point into new isolated PostgreSQL and Storage targets
before any cutover, verify the admitted target composition, journal/schema, references,
owners, tenant/security state and external effects, and keep target deployment
configuration and external secret authority separate. Capture the incumbent
state before a destructive selection. Source credentials and serving state
do not cross by implication. Code rollback against current data requires its
own compatibility proof; data rollback to a prior recovery point intentionally
omits later changes unless independently reconciled. Restore never automatically
clears current quarantine/revocation or replays irreversible external effects.
Cutover and eventual deletion of the predecessor remain separate confirmed
owner operations. The current archive primitives do not yet implement this
complete contract.

## Optional module version and migration source evidence

To improve the preview without relying on a build identifier, retain these
data-free source observations before capture. The same inputs can describe
a proposed target composition.

- `module-registry.json`: an array of complete canonical static registry
  page objects from the authorized module registry read. For GraphQL
  `moduleRegistry`, collect the `data.moduleRegistry` objects in order,
  with `rows { moduleSlug version kind }`, `snapshot` and `totalCount`;
  pass the same returned snapshot on every continuation. The reader exposes
  versions from the compiled registry. The archive tool checks same snapshot,
  count, bounded page size and unique ordered membership; only slug, version
  and kind are retained, not the tenant, settings, enablement or UI labels.
- `migration-plan.json`: exact exported migration-owner inventory from
  `export-migration-plan`.
- `migration-source-report.json`: the matching canonical report from
  [`xtask migrations bind-inventory`](../../../xtask/README.md#migration-consolidation-commands)
  or [`bind-observed-inventory`](../../../xtask/README.md#bind-one-observed-standard-backup-composition),
  including the exported inventory hash, per-step declaration and local
  source input digest. Both files are required when the source report is
  supplied. The archive tool checks exact inventory and declaration binding,
  local file metadata digest and checked local links. It retains only
  recorded applied migration names, contributing module/platform identity,
  local source digest and whether local links were checked; paths, file bytes,
  build metadata and source locations are not included.

These files can be retained independently of the source executable. Supply
them only from a trusted operator-controlled source for the actual installed
composition. They are optional for raw capture when the runtime or source
evidence is unavailable. A supplied invalid or mismatched report fails
capture/packing; a missing report or uncovered migration remains unknown,
never a successful compatibility check. Registry versions are staged
observations, not runtime attestation; the local migration digest does not
cover all transitive compiled inputs or verify that the recorded database
migration executed that code. The archive tool cannot infer stable data-owner
identity from the contributor slug or manufacture an applied-code digest.

## Pack an already captured recovery point

Prepare a **private and immutable** staging directory. The operator or capture
process must already have obtained a coordinated PostgreSQL + Storage copy,
for example by draining writers and deletion jobs before capturing both.
The packer does not connect to PostgreSQL or freeze a running installation.

- `postgres.dump`: the staged custom-format dump.
- `capture.json`: PostgreSQL major and the ordered inventory of permanent objects;
  `source_release` is optional diagnostic metadata.
- `migration-journal.json`: the exact recorded installed journal, observed
  from the same drained source while obtaining the staged dump. Use the
  read-only command below; the packer verifies its structure and digest, but
  cannot prove it matches an externally staged dump until isolated import.
- `modules.toml`: the reviewed source composition, required even for an empty
  Storage inventory. Only canonical module identity, declarations and default
  enablement are projected into the archive, not the original manifest, paths,
  URLs, integration defaults or deployment settings.
- `objects/00000000`, `objects/00000001`, etc.: exactly the files listed in
  inventory order; omit this directory when the inventory is empty.
- Optionally the registry and migration source evidence files described above.

```json
{
  "source_release": "1.2.3",
  "postgres_major": 16,
  "objects": [{"store": "media", "key": "attachments/example", "source_version": null}]
}
```

```sh
PGDATABASE=rustok cargo run -p rustok-backup-archive -- observe-migration-journal > ./staging/migration-journal.json
cargo run -p rustok-backup-archive -- pack ./staging ./platform-backup.tar
cargo run -p rustok-backup-archive -- verify ./platform-backup.tar
```

Run in a private destination directory. Packing streams the files into a
private temporary archive, computes digests, verifies the result, then
publishes without overwriting any existing archive. No credentials or target
deployment settings are accepted in the inventory.

## Capture PostgreSQL during an operator-controlled maintenance window

1. Drain **all** sources of writes to PostgreSQL and Storage, including
   background jobs, pending uploads, and object deletion or lifecycle tasks.
2. While they remain drained, export the permanent Storage objects and their
   inventory as described above (neither `postgres.dump` nor `migration-journal.json` is needed in that directory).
3. Run `capture` and keep the source stable until the command returns.
   The flag is the operator's acknowledgement, not an automatic writer fence.

```sh
PGDATABASE=rustok cargo run -p rustok-backup-archive -- capture --writers-drained ./storage-staging ./platform-backup.tar
```

The command requires an explicit `PGDATABASE` and uses the normal libpq
connection settings and credentials (such as `PGHOST` and `.pgpass`), not
archive metadata. It uses trusted `psql` and `pg_dump` binaries from PATH with
no interactive password prompt. It checks the source's PostgreSQL major
against the inventory, creates a private custom-format dump and verifies the
archive before publishing. The command reads the exact nonempty
`public.seaql_migrations` journal before and after the dump, including
application timestamps. A missing, invalid or changed journal prevents
publication. The writer-drained assertion remains necessary; equal journal
observations are not evidence of a global write fence. The temporary dump and archive require space in
the destination directory. A nonzero PostgreSQL tool exit prevents
publication. The command does not start or stop services, export Storage on
its own, or capture state of an external Events broker.

## Preview the module composition before restore

```sh
cargo run -p rustok-backup-archive -- preview-restore ./platform-backup.tar ./target/modules.toml
# Optionally supply the canonical target export-migration-plan JSON:
cargo run -p rustok-backup-archive -- preview-restore ./platform-backup.tar ./target/modules.toml ./target/migration-plan.json
# Include target identity evidence directory (module-registry.json and/or migration-source-report.json):
cargo run -p rustok-backup-archive -- preview-restore ./platform-backup.tar ./target/modules.toml ./target/migration-plan.json ./target
```

This read-only command verifies the full archive and compares its source
module declarations with the proposed target composition. It reports:

- `missing_modules`: selected source modules absent from the target, including
  source-default-disabled modules that may have retained data.
- `target_default_disabled` and `enablement_candidates`: present modules
  disabled by the target defaults; candidates were enabled by source defaults.
  Full restore requires a composition containing each missing module; the
  explicit partial isolated import permits a named optional-owner exception.
  A present module
  can be reviewed for enablement without rebuilding it.
- `target_default_unknown`: no explicit target default list.
- `additional_target_modules`, `declaration_changes`, and
  `unresolved_versions`: additional owners, declaration drift and unknown
  version declarations, respectively.

The preview includes the exact recorded source journal and its row digest.
An optional migration-owner `export-migration-plan` inventory compares
applied names with the proposed target, reports missing applied identities
and declared target names not yet applied in their exported order. It never
authorizes migrations (`migration_authorized: false`), and does not infer
owner attribution, code identity, schema compatibility or the next safe
execution plan from names. Without an inventory this comparison is null.

The migration-name preview returns `ordered_applied_prefix` only when the
actual archived applied set matches the beginning of the declared target
plan. `target_nontransactional_pending` lists steps declaring that they do
not use a transaction. Membership can be complete while the prefix fails.

With source and target evidence, `identity_preview` reports module version
differences, missing registry observations, extra observed modules, applied
migration contributor changes, local source digest changes and unresolved
comparisons. A newer module version is diagnostic, not itself a refusal.
The staged evidence projection and comparison are read-only. They never
authorize DDL, partial restore or serving.

`forward_review` combines missing module membership, target history/prefix,
nontransactional steps, registry coverage and applied migration contributor/
local-source evidence. Its `candidate_available` means the displayed ordered
prefix and pending steps can be reviewed as the migration owner's bounded
`ExecutionPhase { expected_prefix, steps }` request. This is not schema or
production migration admission (`execution_authorized: false`); never treat
it as permission to run `rustok-migrate up` on an existing installation.
The neutral migration runner revalidates the actual compiled plan and
journal under its PostgreSQL session writer lock. Use the reviewed target
runner only on a separately isolated restored database with independently
authorized exact execution evidence.

The current runner requires the complete applied set to match a global
ordered prefix. Extra module migration identities interleaving earlier in
the target plan, and retained excluded-owner journal histories absent from
the target plan, need the separate restored-history contract before serving.
The [typed recovered-history phase](../../../DECISIONS/2026-12-26-restored-journal-migration-phase.md)
rederives the active pending plan from the actual executable inventory and
preserves the full captured journal. Targeted CI tests it against the
partial fixture with retained Business Plus history and an interleaved
new owner. The operator-confirmed isolated handoff invokes it only against the reviewed
compiled target; independent owner/source/schema/security admission is required. Do not edit or discard
journal rows to manufacture a prefix.

A target superset may satisfy membership; this is not compatibility or an
authorization to restore. Compare actual admitted owner package and migration identities, the
supported forward plan and effective tenant module state separately.
Module defaults are not live tenant grants. The preview never enables,
installs, grants, runs migrations or replaces data and always reports
`restore_authorized: false`. The low-level isolated import commands remain
non-serving inspection primitives.

## Acknowledge and import without named missing optional modules

Use this only when you deliberately cannot add every missing optional
native module. The default full-restore compatibility rules remain strict.
Inspect the source/target composition first, then name **every** missing
optional module explicitly:

```sh
cargo run -p rustok-backup-archive -- preview-partial-restore ./platform-backup.tar ./target/modules.toml business_plus
```

The preview verifies and hashes the exact archive bytes, binds the target
composition digest and the exact sorted exclusion set, reports any observed
source version and known migration contributor names, and warns that
owner data status is unknown. Acknowledgment does not assert that the
excluded module has no data. Missing Core/required/selected deployment
extension modules, a retained source owner depending on an excluded
module, unnamed missing modules or unnecessary exclusions are refused.
A contradictory observed source registry is not silently ignored.

To acknowledge the exact preview and import into a new isolated database:

```sh
PGHOST=restore-lab PGDATABASE=postgres PGUSER=restore_operator \
  cargo run -p rustok-backup-archive -- restore-db-partial --isolated-target --trusted-archive \
  --acknowledge <preview-acknowledgement-sha256> ./platform-backup.tar \
  ./private-restore-parent ./target/modules.toml business_plus
```

Use the hash from the preview JSON, not a generic force flag. The command
stages and checks the entire archive again; a changed archive, target
manifest or missing-owner set invalidates acknowledgement before PostgreSQL
is contacted. The exact same isolated database importer preserves all
database rows, objects staged from the archive and the applied journal,
including excluded-owner data/history; it does not drop, filter or
reassign owner records. The JSON receipt and private
`partial-restore-plan.json` / `partial-import-receipt.json` identify the
new non-serving database and exclusions. Local Storage can be rebuilt
independently from the same archive with `restore-local-storage`. The
database receipt does not claim that Storage was imported.

This is an explicit isolated partial **import**, not a serving deployment
or an authorization receipt from Auth/RBAC. The plan binds the reviewed
target declaration, not its installed runtime or host identity. The
operator still owns isolation/trust acknowledgement; the recorded receipt
always has `migration_authorized: false` and `serving_authorized: false`.
Ordinary prefix-only migration execution cannot account for retained
excluded-owner history. The separate typed restored-history phase and explicit CLI handoff are
verified in isolated fixtures; stock cross-scope admission remains open. No force option bypasses current owner-aware
admission or inactive owner access and serving gates.

## Reviewed full database restore (default)

For a complete recovery, use the exact same reviewed import mechanism as
partial mode, but require **all** source modules in the target declaration.
A target superset is allowed; no exclusions are inferred or permitted.
`restore-db` without a target remains the lower-level isolated inspection
primitive, not a reviewed installation restore.

```sh
cargo run -p rustok-backup-archive -- preview-full-restore ./platform-backup.tar ./target/modules.toml
PGHOST=<isolated-postgres-host> PGDATABASE=postgres PGUSER=<restore-owner> \
  cargo run -p rustok-backup-archive -- restore-db-full --isolated-target --trusted-archive \
  --acknowledge <preview-acknowledgement-sha256> ./platform-backup.tar \
  ./private-restore-parent ./target/modules.toml
```

The receipt outcome is `isolated_full_database_import` with no excluded
owners. It binds to the exact archive, target declaration and mode and is
stored with `full-restore-plan.json` and `full-import-receipt.json` in
the same private staging directory as the verified payload. The receipt's
database name must match the one derived from that directory; it is not
a destination-selection input. The reviewed importer also observes the
PostgreSQL primary's cluster system identifier and newly created database
OID, from the canonical catalog query before and after import. It requires
a non-superuser restore operator provisioned with permission to read
`pg_catalog.pg_control_system()` on the maintenance and fresh target
database. The tool never grants this permission or creates a privileged
role; absence fails closed before database creation when detected on the
maintenance connection. The raw inspection primitive remains unchanged.
The private receipt now carries `database_identity`; older pre-release
receipts must be regenerated via a new reviewed isolated import rather than
guessing identity. [Run 51985886227](https://github.com/RusTokRs/RusTok/actions/runs/51985886227)
on `d92e15fd` passed fifteen exact unit invocations, both physical fixtures,
formatting and stock CLI compilation. Missing catalog permission refused
before creation; a wrong OID and a same-name foreign-cluster database
with captured journal refused before DDL.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51985886227/artifacts/17926916364). Both modes import the complete dump,
check the original journal, and keep migration and serving authorization
false. Recheck current target and archive before preparing a migration
request; a partial receipt cannot substitute for a complete receipt.
[Run 51979751467](https://github.com/RusTokRs/RusTok/actions/runs/51979751467)
on `6f4d2733` passed fourteen exact unit invocations, both physical
fixtures, scoped formatting and stock composition-base CLI compilation.
The real complete import and handoff migrated the synthetic superset with
two interleaved pending steps, kept both original journal rows and
timestamps, repeated without writes and refused missing owners, stale
acknowledgement, wrong mode and a redirected receipt.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51979751467/artifacts/17924547461).
The separately signed target release and the actual stock target
installer's inventory can now be compared using
[`rustok-cli install inspect-backup-target`](../rustok-installer-cli/README.md#inspect-a-signed-backup-target).
This is read-only target evidence, not cross-scope execution or serving authority;
[Installer CLI run 51981334643](https://github.com/RusTokRs/RusTok/actions/runs/51981334643)
passed signed target inspection and the stock Core binary with unusable
database settings, along with the existing fifteen focused installer
checks. [Regression 51981334633](https://github.com/RusTokRs/RusTok/actions/runs/51981334633)
passed the sixteen archive/migration scenarios and stock migrator check.

## Prepare and run an isolated restored migration phase

After acknowledged full or partial database import, prepare a read-only handoff using
its private staging directory and the proposed target's exact canonical
`export-migration-plan` file and registry/source reports:

```sh
# Use prepare-partial-migrations instead for an explicitly partial receipt.
cargo run -p rustok-backup-archive -- prepare-full-migrations \
  ./platform-backup.tar ./private-restore-parent/rustok-restore-EXAMPLE \
  ./target/modules.toml ./target/migration-plan.json ./target > restored-phase.json
```

The output request includes `import_acknowledgement_sha256` for either mode;
reprepare transient pre-release requests using the earlier partial-only field.
It binds the exact archive, target declaration, isolated
database name, cluster system identifier, database OID and prior reviewed
import acknowledgement, captured rows/contributors,
excluded modules, and exact exported target inventory hash. The archived
and target registry/source evidence must be present and consistent; active
applied migration contributors and declared local source digests must match.
Absent applied rows must be attributable to the named excluded owners.
An incomplete or changed receipt, unsupported nontransactional step, or
inventory contributor outside the intended module set refuses preparation.
The raw target migration order is only a candidate: the target executable
runner rederives it from its actual linked inventory and checks all
prerequisites and original journal timestamps.

With the trusted, target-specific `rustok-migrate` executable and an
explicitly isolated restored database connection, review the JSON and use
its `acknowledgement_sha256`:

```sh
DATABASE_URL=<isolated-restored-db-url> rustok-migrate restore-phase \
  --schema standard --isolated-target --acknowledge <request-sha256> restored-phase.json
```

The chosen `standard` or `iggy` inventory is re-exported and its exact
canonical declaration digest must match before connecting. The runner
checks the named isolated database, its cluster system identifier and OID,
non-superuser owner, PUBLIC CONNECT denial and exact captured history under
the shared session lock before and after every step. Catalog identity is
not proof of a network endpoint or of independently authorized cutover. Repeat
with the same reviewed request to resume only committed pending steps.
Completion is isolated migration evidence, never permission to route
traffic or run workers. The acknowledgement is not an authenticated
signature, runtime attestation or authorization to execute untrusted code.

**Current installation binding limitation:** Standard stock scoped builds
record `m20250101_000000_bind_standard_scope_...` (scope-specific) in the
migration journal, and Iggy uses its own installation marker. Changing the
owner set can change the Standard marker even when all domain migrations
remain compatible. Such a mismatch is an explicit blocker, not an omitted
module or pending data migration. Marker rebinding needs a separate
owner-approved compatibility, journal-history and active-schema admission
contract before arbitrary stock composition restore; never delete or
fabricate a binding row. The scoped CI fixture exercises the shared
target runner with synthetic executable owners, not this still-open
stock rebinding path.

`preview-restore` now returns `installation_binding_review` alongside
the raw changed names, with original and target declarations and
`same_declaration`, `standard_scope_change` or
`unsupported_layout_change`. An unmarked declaration is not a verified
layout. Multiple, conflicting or malformed reserved names fail closed
even if the source and target names match. The classifier does not
authorize execution or serving; the separate
[admission contract](../../../DECISIONS/2026-12-26-restored-journal-migration-phase.md#standard-composition-change-and-layout-admission)
keeps original binding provenance and the currently admitted scope distinct.
[Run 51975747318](https://github.com/RusTokRs/RusTok/actions/runs/51975747318)
on `e8ef75ba` passed thirteen exact unit invocations, both physical
fixtures, scoped formatting and stock composition-base CLI compilation.
The canonical planner refused ambiguous and foreign-owner markers;
[redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51975747318/artifacts/17922234112).

## Review migration steps for a changed Standard scope

When a reviewed full/partial import has a different Standard scope marker,
use the separate **read-only** handoff. It re-verifies the same archive,
target declaration and private import plan/receipt, then captures source
owner evidence and exact target export. It allows retaining the historical
platform marker as provenance, not as an omitted module. The new target
fresh-only marker is excluded from the candidate data steps.

```sh
cargo run -p rustok-backup-archive -- prepare-standard-scope-review --full \
  ./platform-backup.tar ./private-restore-parent/rustok-restore-EXAMPLE \
  ./target/modules.toml ./target/migration-plan.json ./target > scope-review.json
rustok-migrate review-standard-scope --acknowledge <request-sha256> scope-review.json
```

Use `--partial` only for a previously reviewed partial import. The target
migration executable verifies the exact request and linked Standard
inventory, including marker owner and prerequisites, and returns the
retained source binding, deferred target binding and pending data steps.
It refuses any layout conversion, unchanged declaration, foreign owner
or step requiring the deferred marker. No database is connected. The
ordinary `restore-phase` write command still refuses this candidate.
The plan is not source layout/code proof, owner authorization or a
serving receipt. Independent authenticated target admission and execution
remain open. [Run 51987664635](https://github.com/RusTokRs/RusTok/actions/runs/51987664635)
on `a1ab15e0` passed fifteen exact unit invocations, both physical
fixtures, scoped formatting and actual stock Core exporter and
`review-standard-scope` command with no database. Candidate execution
through the ordinary write command was refused.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51987664635/artifacts/17928260467).

The changed-scope candidate can now be submitted through the separate
`rustok-migrate restore-standard-scope` isolated execution command,
**only** with independently signed recovery authorization and a separately
provisioned trusted key. See the
[migration owner contract](../rustok-migrations/README.md#signed-isolated-standard-scope-execution).
The archive utility neither issues the authorization nor supplies the key.
The issuer/admission and serving workflow remains open.
[Run 51989425801](https://github.com/RusTokRs/RusTok/actions/runs/51989425801)
on `d6b8901c` passed fifteen exact unit invocations, both physical fixtures,
stock Core CLI checks and formatting. The real signed isolated fixture
committed two domain steps, rolled back a deliberately failed step,
resumed and replayed, preserved original history and never ran the
new binding marker. Stale/foreign/modified authorizations failed.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51989425801/artifacts/17927718999).
The executor now requires a new private completion receipt path and
observes the actual terminal journal under the same lock before writing
a no-clobber document. [Run 51991354474](https://github.com/RusTokRs/RusTok/actions/runs/51991354474)
on `ebd93a8a` passed fifteen exact unit invocations, both physical fixtures,
stock Core CLI checks and formatting. The signed fixture refused partial,
tampered and recomputed-hash completion evidence, preserved original journal
timestamps, and produced identical terminal evidence on replay without
clobbering a prior file. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51991354474/artifacts/17928868771).

A separate [read-only terminal verifier](../rustok-migrations/README.md#scope-completion-evidence)
now rechecks the signed reviewed request, actual linked inventory and full
live journal under the canonical migration fence. It refuses wrong targets,
concurrent migration writers and forged or drifted journal timestamps.
It does not issue authority, repair journal rows, verify owner schema or
authorize serving. [Run 51993308434](https://github.com/RusTokRs/RusTok/actions/runs/51993308434)
on `4a9b5b76` verified independent journal observation and refusal of
concurrent writer, tampered receipt, foreign target and live drift.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51993308434/artifacts/17929738571).

## Stage an archive for restore without touching the installation

```sh
cargo run -p rustok-backup-archive -- stage-restore ./platform-backup.tar ./private-restore-parent
```

Use an existing private parent directory. A successful command prints the new
staging directory path. It contains `postgres.dump`, the numbered Storage
payloads, and the verified `manifest.json` with original Storage identities.
The output never uses object keys as filenames. The command checks the
same bytes it writes, then writes the inventory last. It doesn't reuse
earlier staging directories. On a normal error the temporary directory is
removed. After a crash, discard incomplete or unreported staging directories.

Staging is not an import: it does not execute SQL, change Storage, apply
migrations, or use the source manifest to set the destination's deployment
topology. Protect these files as production data and remove them after use.

## Import PostgreSQL into a new database on an isolated instance

```sh
PGHOST=restore-lab PGDATABASE=postgres PGUSER=restore_operator \
  cargo run -p rustok-backup-archive -- restore-db --isolated-target --trusted-archive \
  ./platform-backup.tar ./private-restore-parent
```

Use a dedicated PostgreSQL instance that serves no live traffic, and a
non-superuser restore role with `CREATEDB`. Provide a single explicit
`PGHOST` and a plain maintenance database name in `PGDATABASE`. This
initial import supports the same PostgreSQL major as the archive. The two
flags acknowledge operator responsibilities; neither verifies network
isolation nor authenticates an archive. **Only import a trusted dump**:
database dumps can contain executable SQL; SHA-256 checks only integrity.

The archive is fully verified before PostgreSQL is contacted. The tool
creates a randomly named database from `template0`, grants no public
connection access, and imports in one transaction without source owners or
grants. It reads the restored journal back and compares all names and
applied timestamps with the archive claim before reporting success. A
mismatch leaves only an isolated failed database for manual inspection;
no target is selected. It does not accept an existing destination database or use
`pg_restore --create`/`--clean`. When import fails, it reports the new
database for inspection or manual cleanup and does not drop it. On success,
it prints the database name and private staging directory for the next step.

This is not a full RusTok restore. No application or workers are started.
Storage still needs to be imported separately; target deployment settings,
role grants, module compatibility and migrations must be handled before the
target can serve traffic.

## Rebuild an isolated Local Storage root

```sh
cargo run -p rustok-backup-archive -- restore-local-storage ./platform-backup.tar ./private-restore-parent
```

The command creates a fresh directory beneath the existing private parent,
loads objects through the normal RusTok Local Storage adapter, and checks
their sizes and hashes again by reading them back under the original keys.
On success it prints the new directory. It never updates an existing root or
changes the target's deployment settings. The destination uses one physical
Storage root and accepts portable lowercase keys. If logical stores contain
the same key, the import fails.
Provider-versioned objects are rejected: this command cannot reproduce a
provider version or know whether restored database records require it.
S3-compatible and multi-root restore are not implemented by this command.

The reusable `restore_local_storage` and `verify_local_storage` library
entry points are async and use the caller's Tokio runtime. Archive reads,
staging and physical directory inspection run on the blocking executor;
only the standalone CLI constructs a runtime. Callers in the future Backup
control plane await these typed operations rather than starting a nested
executor. [Run 52002944410](https://github.com/RusTokRs/RusTok/actions/runs/52002944410) on `0830b083`
passed all twenty targeted invocations, direct async restore/verification
in the physical fixture and standalone CLI checks. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52002944410/artifacts/17933761706).


Do not route traffic to this directory until the database, module
compatibility and target deployment settings have been verified together.

### Independently verify restored Local Storage

```sh
rustok-backup-archive verify-local-storage --writers-drained \
  --archive-sha256 <reviewed-archive-sha256> ./platform-backup.tar ./existing-private-root
```

With writers and mount changes fenced by the operator, this Unix-only
read-only path first verifies all archive bytes and compares the exact
reviewed archive digest. It then examines the existing private real
directory, exact expected file and directory set (including hidden
or extra entries), and reads original object keys through the native
Local Storage adapter. No extra/missing entry, different payload,
symlink, hardlink, cross-device descendant, special file or root
replacement is accepted. The tree index is bounded to 200,000 entries
and 64 MiB of indexed paths. A missing root is never provisioned.
The report identifies the archive and host-local root device/inode,
object count and total bytes, not object keys or contents.
This observation does not prove writer/mount fencing, source authenticity,
database owner references, active schema or permission to serve traffic.
[Run 51994478194](https://github.com/RusTokRs/RusTok/actions/runs/51994478194)
on `de835dc6` passed fifteen exact unit invocations, both physical fixtures,
stock CLI checks and formatting. The fixture independently checked three
objects (8,388,645 bytes, including empty and multipart), exact replay and
refusal of different bytes, missing/extra/hidden entries, links, wrong
archive digest and missing root without repair. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51994478194/artifacts/17930296160).

Archive-perfect bytes do not prove owner references. The separately selected
owners supply database-first diagnostics: [Media Ready and Active references](../../modules/rustok-media/docs/README.md#restored-ready-reference-verification)
and [Translation interchange references](../../modules/rustok-translation/docs/README.md#restored-interchange-reference-verification).
Modules' artifact namespaces and retained copies remain under the
[existing Modules owner boundary](../../modules/rustok-modules/docs/README.md).
Backup must compose these independently admitted observations for all actual
data owners, including custom owners and retained exclusions; no generic
cross-owner SQL or inference from a module slug.
The [combined recovery coverage verifier](../rustok-migrations/README.md#review-an-exact-restored-owner-coverage-bundle)
compares the exact terminal DB/journal, verified archive and host-local
Storage placement from nominated owner/tenant observations and rechecks
the live journal and schema. It now requires purpose-specific independent
signed verification evidence, with a distinct configured key and current
policy revision; neither an unsigned roster nor the signature alone grants
serving authority.

## Format 3

Use an uncompressed tar of regular files, in this order:

1. `postgres.dump`: a PostgreSQL custom-format dump.
2. `objects/00000000`, `objects/00000001`, and so on: raw bytes, one entry per
   permanent Storage object. An empty Storage inventory is valid.
3. `manifest.json`: the JSON record below, then standard tar end blocks.

```json
{
  "format_version": 3,
  "source_release": "1.2.3",
  "postgres_major": 16,
  "composition": {
    "declared_manifest_sha256": "<lowercase hex SHA-256>",
    "modules": [{
      "slug": "media", "crate_name": "rustok-media", "source": "path",
      "version": null, "source_revision": null, "runtime": "module",
      "required": false, "dependencies": [], "features": [],
      "enabled_by_default": true
    }]
  },
  "migration_journal": {
    "entries": [{"version": "m20250101_000001_example", "applied_at": 1735689600}],
    "entries_sha256": "<lowercase hex SHA-256 of canonical ordered entries JSON>"
  },
  "database": {"bytes": 1234, "sha256": "<lowercase hex SHA-256>"},
  "objects": [{
    "store": "media",
    "key": "attachments/example",
    "source_version": null,
    "payload": {"bytes": 567, "sha256": "<lowercase hex SHA-256>"}
  }]
}
```

The list is in payload order. The logical `store` and exact `key` identify
the object; do not interpret either as a filesystem path. The optional source
version is evidence of the version copied, not a new provider's version ID.
Metadata is limited to 16 MiB and 100,000 objects. Payloads are hashed as
streams without extracting or loading an object into memory.

The module list is ordered by slug and validated against the canonical
composition graph. The journal contains 1 to 4,096 entries ordered by
bytewise migration name with no duplicates, and a SHA-256 of its canonical
ordered JSON entries. This is a row digest, not a migration source digest.
The optional `identity_evidence` field contains data-free registry and applied
migration contributor/source projections when supplied (omitted when absent).
Archives already created as format 3 without this field remain readable;
missing evidence cannot imply compatibility. The previously verified pre-release formats 1 and 2 lack required current
identity evidence and are rejected by format 3; inspect them with their
original utility instead of inventing missing metadata. This does not
define a published archive compatibility policy.

A valid archive is not evidence of provenance or a consistent capture. A
future capture command must obtain a single PostgreSQL + Storage recovery
point. A future restore must separately validate release/module compatibility
and referenced objects before switching traffic, keep target deployment
settings rather than source topology, and must never treat archive contents
as credentials or instructions. Protect archives as production data. This
utility does not perform unattended live capture, activate an installation, or expose admin actions.


### One-shot scheduled capture (Unix, catalog-control)

The privileged offline adapter requires a previously configured schedule and
vault, independent Backup control configuration, the same explicit libpq
source connection as ordinary capture, and trusted
`RUSTOK_BACKUP_CAPTURE_SOURCE` JSON:
`{"database":"app","identity":{"system_identifier":"<decimal cluster id>","database_oid":123}}`.
The source role requires permission to observe `pg_control_system()`.
The operator must independently drain writers and stage the complete owner
Storage inventory, and maintain exclusive source/staging/vault and mount
control throughout. This command does not establish those fences itself.

    rustok-backup-archive capture-due --writers-drained --claim-id <uuid> --worker-id <uuid> --revision <n> <storage-staging-dir>

The adapter checks the physical source pin before and after capture, uses
the existing quiesced PostgreSQL + Storage implementation, then registers
the exact verified digest, publishes through the enrolled local vault and
records a terminal receipt only after readback. Duplicate or lost responses
do not rerun capture. A recorded successful retry re-verifies the actual
copy; an unresolved failure requires independent operator reconciliation.
No timer, automatic writer drain, RBAC, remote vault or serving authority is
provided by this command. [Run 52067350241](https://github.com/RusTokRs/RusTok/actions/runs/52067350241) on `8989e5b3` passed all 24 exact targeted invocations and scoped formatting. The independent PostgreSQL schedule fixture verified concurrent claims, revision conflict refusal and restart replay. The one-shot fixture refused a substituted source identity, captured the actual PostgreSQL dump and staged Storage object, verified its durable vault copy and immutable publication, replayed the receipt without a second capture, refused another claim for the same slot and refused to silently recreate a missing published copy. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52067350241/artifacts/17959164923).

### Automatic Local Storage staging for a due capture

For a drained installation with native Local Storage, the adapter can
construct its own private staging tree instead of taking a caller-prepared
object list. Configure the independent physical source root with
`RUSTOK_BACKUP_CAPTURE_LOCAL_ROOT` (existing canonical private directory),
`RUSTOK_BACKUP_CAPTURE_LOCAL_DEVICE`, `RUSTOK_BACKUP_CAPTURE_LOCAL_INODE`
and `RUSTOK_BACKUP_CAPTURE_POSTGRES_MAJOR`. Provide a separate canonical
directory containing `modules.toml` and, when available, the canonical
`module-registry.json`, `migration-plan.json` and
`migration-source-report.json` identity evidence.

    rustok-backup-archive capture-due-local --writers-drained --claim-id <uuid> --worker-id <uuid> --revision <n> <source-evidence-dir>

The due claim is acquired before copying. The walker includes all canonical
regular objects, including unreferenced bytes, under the pinned root. It
preserves exact keys (the shared logical store label is `local`), including
zero-length objects. Empty directories are not Storage objects. Hidden,
noncanonical, linked, special, cross-device or group/other-writable entries
are refused; object count, path index and description bytes are bounded.
The private stage is built with create-only files and checked against the
archive inventory. Re-observe the full source tree and metadata after
staging and again after the PostgreSQL dump; any observed change refuses
publication and leaves an unresolved claim. Source root and vault must be
disjoint. Source identity evidence is copied from bounded allowlisted regular
files. No owner completeness, external/S3 coverage, storage mount authority
or global writer drain is implied. A trusted deployment operator still owns
the drain and mount fence for the whole backup. [Run 52071281207](https://github.com/RusTokRs/RusTok/actions/runs/52071281207) on `7f7fedd` passed all 25 exact targeted invocations and scoped formatting. Exact Local Storage staging accepted regular and zero-length files, refused wrong root, symlinks, hardlinks, hidden entries and observed same-length change; the scheduled PostgreSQL capture copied the real pinned root without a caller object list and independently matched the archived keys and bytes against that root. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52071281207/artifacts/17959974142).


### PostgreSQL table-write exclusion during native Local Storage capture

The `capture-due-local` path now holds a dedicated PostgreSQL transaction
with SHARE locks on an exact bounded roster of non-system ordinary,
partitioned and materialized tables. The role needs the actual lock
privileges and the source identity observation grant. Existing writers must
finish within the bounded lock wait (5 seconds per lock, 30 seconds for
acquisition); refusal leaves the claim unresolved. Ordinary table DML from
other sessions conflicts with this fence while reads remain possible.
Foreign tables are refused. Verify the pinned database and the live granted
lock roster before capture and after staging/dump; publication refuses if
the session or roster changed. Release by rollback before catalog/vault I/O;
process exit also releases the transaction without altering grants or data.
Idle transaction expiry (15 minutes) fails closed rather than holding a
lost session indefinitely. This is not a DDL, sequence, large-object,
external effect, complete owner roster or global process/mount fence.
Operators must still drain all application and external writers and preserve
the source mount throughout capture. [Run 52073085894](https://github.com/RusTokRs/RusTok/actions/runs/52073085894) on `deda7cbc` passed 26 exact targeted invocations and scoped formatting. The actual PostgreSQL capture held the fence; an independent writer was blocked, reads remained available, existing contention refused within the bounded wait and rollback/session exit released the locks. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52073085894/artifacts/17962150340).


### Explicit managed local Docker writers

For a deployment with an independently admitted local Docker daemon and
writer container roster, `capture-due-managed-local` can stop those writers
gracefully before the table fence and Local Storage staging, then resume only
the containers that were running. Configure `RUSTOK_BACKUP_DOCKER_WRITERS`
from trusted deployment configuration (not restored data):

    {"daemon_id":"<docker info ID>","installation_id":"<uuid>","writer_ids":["<64-character exact container ID>"],"stop_timeout_seconds":60}

Each nominated container must have `io.rustok.backup.writer=true` and
`io.rustok.backup.installation=<uuid>` labels and the standard SIGTERM stop
signal. The adapter uses the local Unix socket, checks the daemon ID and
exact labeled roster before every transition, uses bounded direct Docker
commands (no shell), and checks original process start/restart evidence,
clean exit status and absence of OOM kill. It never runs Compose up/recreate
or changes container configuration. Previously stopped writers are not started.

    rustok-backup-control init-writer-drain --confirm
    rustok-backup-archive capture-due-managed-local --external-writers-drained --claim-id <uuid> --worker-id <uuid> --revision <n> <source-evidence-dir>
    rustok-backup-control writer-drain-status --claim-id <uuid>

The exact initial plan is committed in the independent Backup control
database before any stop. Observed clean drain and resumption are separate
immutable checkpoints. Capture failures after a fully observed clean drain
attempt to resume the exact original running set; partial stop, daemon loss,
unexpected restart or uncertain resumption leave an unresolved intent and
block new claims/abandonment/publication until reconciled. No automatic
retry or takeover of an ambiguous intent is provided. Explicit operator
reconciliation is available as described below.
This adapter does not prove fleet completeness, provider/external quiescence,
mount authority, current operator RBAC or service health. All non-nominated
writers and external effects must independently be fenced. [Run 52075225629](https://github.com/RusTokRs/RusTok/actions/runs/52075225629) on `04dff628` passed all 26 exact targeted invocations and scoped formatting. The disposable Docker fixture stopped the initially running container, retained the previously created/stopped container, captured the actual PostgreSQL + Local Storage bytes and resumed only the original running writer with durable stop/resume checkpoints. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52075225629/artifacts/17962561563).


### Interrupted managed writer drain reconciliation

Initialize the independent reconciliation schema before any schedule operation
after upgrading the writer-drain schema:

    rustok-backup-control init-writer-reconciliation --confirm
    rustok-backup-control writer-drain-status --claim-id <uuid>
    rustok-backup-archive reconcile-writers --claim-id <uuid> --actor-id <uuid> --confirm-no-capture-running

The operator must independently confirm the original capture and any delayed
supervisor command are no longer running. The normal managed capture and
explicit reconciler also share a claim-scoped PostgreSQL transaction advisory
lock; a second live operation is refused. A lost database session is not
proof that the original worker stopped. The independent control ledger first
records the exact reconciliation actor/intent, then the adapter verifies
the same daemon and labeled roster. Already running original writers stay
running; only original running writers with the exact cleanly exited
incarnation can start. A forced/uncertain exit needs independent operator
recovery; initially stopped writers must still be identical. On completion,
record the observed original running/stopped state. Exact completed retries
return the historical receipt without restarting, conflicting actors refuse.
The receipt permits explicit claim abandonment without rewinding the firing;
it never grants successful archive publication. Health, current RBAC,
external activity and global fleet admission remain separate. [Run 52078878572](https://github.com/RusTokRs/RusTok/actions/runs/52078878572) on `24c87420` passed all 26 exact targeted invocations and scoped formatting. The real disposable Docker fixture interrupted after clean stop and before the drain checkpoint, refused concurrent reconciliation and premature abandonment, restored only the original running writer, retained the stopped writer, replayed the immutable observation without a second start and refused successful publication before explicit abandonment. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52078878572/artifacts/17963579697).


### Independent managed schedule executor

The offline adapter can now poll the independent Backup control database
and execute an eligible configured managed Local Storage capture itself.
Only use this service when the deployment independently maintains the
non-nominated/external writer and mount fences throughout its lifetime;
the explicit flag states that operational prerequisite, not a discovery
mechanism. Use the same independently trusted PostgreSQL, vault, Local
Storage, Docker roster and source evidence configuration as managed capture.

    rustok-backup-archive schedule-worker --external-writers-fenced --worker-id <uuid> --poll-seconds 30 <source-evidence-dir>

The database clock and canonical schedule revision/claim logic are the sole
eligibility authority. Idle/disabled or blocked ticks do not open the source,
vault or Docker supervisor. Each actual due attempt has a new UUID, but
the existing transaction claim admits only one firing for the slot, and an
unresolved attempt blocks future work. There is no timed takeover or replay.
Poll intervals 1–300 seconds are supported. The process emits changed
outcomes as JSON lines. An error exits without blindly retrying a privileged
effect. SIGTERM/SIGINT received during a claim do not cancel the
stop/capture/resume future; the worker resolves it before leaving the loop.
The deployment supervisor must signal the worker itself and allow enough
shutdown grace for the capture, not kill child dump or Docker commands.
A forced kill remains an interrupted intent requiring operator reconciliation.

For a trusted external timer, one invocation of the same eligibility/claim
logic is available:

    rustok-backup-archive schedule-tick --external-writers-fenced --worker-id <uuid> <source-evidence-dir>

No timer in an application web request, production service installation,
automatic external fleet authority, RBAC or serving admission is implied.
[Run 52081093376](https://github.com/RusTokRs/RusTok/actions/runs/52081093376) on `73f3e978` passed all 26 exact targeted invocations and scoped formatting. The real standalone worker waited on the database clock, acquired the due claim, received SIGTERM while the claim was outstanding and completed archive publication and writer resumption before exiting successfully. Idle and blocked ticks accepted deliberately invalid source configuration without invoking capture. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52081093376/artifacts/17965096807).

The same exact scheduled capture CI fixture now also requires a cold restore
of its byte-identical published archive into a newer synthetic composition,
with the original vault copy absent and both disposable source and control
databases refusing connections. The new target must preserve historical
journal rows and object hashes, apply only the two reviewed new migrations,
and exclude later source data and objects. The original source and control
publication must survive unchanged. [Roundtrip 52116387575](https://github.com/RusTokRs/RusTok/actions/runs/52116387575) on `88e5dbb` passed all 29 exact invocations and scoped formatting, including the cold-restore receipt (2 captured journal rows, 4 restored rows, 2 verified objects, unchanged original publication and source, no serving authority). [Roundtrip 52117187064](https://github.com/RusTokRs/RusTok/actions/runs/52117187064) on `e9efc3c` repeated the same successful proof among all 30 exact invocations. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52117187064/artifacts/17978893873). This does not authorize serving, cutover or production recovery.

## Review exact migration history before creating a restore database

For the same installation-schema declaration, prepare the complete historical
journal, contributing source owners, named optional exceptions, exact target
inventory digest and pending ordered migrations without restoring a database
or writing any Storage object. Use the selected archive's independently
known SHA-256 and exported target evidence:

```sh
rustok-backup-archive preview-restored-history --full --archive-sha256 <archive-sha256> \
  backup.tar target/modules.toml target/migration-plan.json target > history-candidate.json
```

For a deliberately incomplete composition, replace `--full` with
`--partial` and append every distinct missing optional module slug after the
target evidence directory. The existing reviewed import policy refuses
required owners and retained dependencies, retains all historical journal
rows including omitted owners, and never infers absent data. The same
source/target registry, contributor and local migration source checks now
feed both this diagnostic candidate and the later receipt-bound migration
request. Unsupported layout change, changed Standard binding (separate
scope workflow), missing/unaccounted history and unsupported pending
nontransactional migration refuse this ordinary review.

For a changed Standard composition, use `--standard-scope-full` or
`--standard-scope-partial` instead. The latter still requires the exact
named optional exclusions. The independently known archive digest and
target evidence are required as above. The candidate checksum binds both
original and target installation declarations, the complete captured
history, and only pending data steps. Retain the old platform marker if
present, do not run the new fresh-only marker. The linked reviewer
independently computes both declarations, deferred marker, exact pending
data migrations and prerequisites. Unchanged declarations in explicit
scope mode and Standard/Iggy conversions are refused. This is diagnostic
only; the existing receipt-bound `prepare-standard-scope-review` and signed
isolated execution remain separate.

The candidate is not an operational request: no isolated database identity
exists yet, and execution/restore/serving flags are false. Acknowledgement
binds its contents but is not a signature. Run the target's linked
`rustok-migrate review-restored-history` with independently selected archive
and target manifest digests (see [migration review](../rustok-migrations/README.md#review-restored-history-before-import)).
Only the linked migration owner can verify actual prerequisites and ordered
pending steps; do not treat the offline candidate alone as proof.
Require independent [signed target inspection](../rustok-installer-cli/README.md#inspect-a-signed-backup-target),
current operator authority, source provenance, data/schema checks and the
subsequent isolated receipt-bound migration before serving. [Roundtrip 52242961796](https://github.com/RusTokRs/RusTok/actions/runs/52242961796) on `220a5fe` passed all 38 exact targeted invocations and scoped formatting, including the real isolated PostgreSQL forward-roundtrip: full/named partial history review before import, preserved omitted-owner history, selected identity/ordered step/dependency refusal and equality to the later receipt-bound phase. The stock migration binary compiled; this profile exercises the linked planner and archive command, not a separate invocation of the new stock migration CLI subcommand. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52242961796/artifacts/18027939630).

The candidate now retains the complete target registry roster, including
non-migration modules, using the same validated owner identity report as
the post-import derivation. Target registry always-on classification must
agree with the target declaration. Use
[the signed target history inspection](../rustok-installer-cli/README.md#bind-a-reviewed-archive-history-to-the-signed-target)
to compare that roster and canonical migration chain with the actual
compiled distribution and independently signed target receipt. This remains
read-only evidence, not an import or serving permit.

### Shared schema without a standalone module

The target export can explicitly declare a contributor whose schema is part
of the installation even when the standalone runtime is absent. Core's
Flex attached/historical schema is such a case. The source archive retains
its exact applied contributor history; a historical export without the new
marker can be compared to a newer target only when that target explicitly
accounts for the owner and all applied identities and source fingerprints
match. The reviewed report separates the actual registered module roster,
source and target shared-schema contributors, and named optional exclusions.
The linked migration owner independently re-derives the shared-schema list
from the signed target inventory; any unexplained contributor or attempt to
exclude retained shared schema fails. No module is installed or enabled by
this diagnostic. Removing a previously registered optional runtime while
retaining its schema remains a separate admission policy.

[Roundtrip 52251676681](https://github.com/RusTokRs/RusTok/actions/runs/52251676681) on `f5edd6a` passed all 38 exact targeted invocations and scoped formatting. The historical schema-only fixture verified fresh isolated import and two forward steps, preserved original rows, journal timestamps and object hash, and refused unexplained or forged contributors before database creation. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52251676681/artifacts/18031924272).

[Roundtrip 52307134424](https://github.com/RusTokRs/RusTok/actions/runs/52307134424) on `34c0707` passed all 38 exact targeted invocations and scoped formatting. The disposable PostgreSQL fixture captured the original scope marker through the real fresh StepRunner; archive pre-import review preserved that row and timestamp, deferred the new marker, derived two pending data steps, checked named partial and wrong-mode/forged binding/steps refusal, and matched the later receipt-bound unmarked-to-scoped plan without creating a database during review. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52307134424/artifacts/18055553434).

The actual source and intended target binary can now supply the same
`module-registry.json` and `migration-plan.json` file contents before the
application database is available. Use
[offline linked composition observation](../rustok-installer-cli/README.md#observe-the-linked-backup-composition-offline)
and compare the hashes; the pages contain only compiled native membership,
not tenant enablement. The archive reader still needs an independently
bound local migration source report to review applied source identity.
For a freshly built Standard CLI, the
[local source binder](../../../xtask/README.md#bind-one-observed-standard-backup-composition)
now produces the ordered `migration-source-report.json` from the selected
binary, its Cargo dep-info and exact Git source. Its nested `observation`
contains the corresponding exact plan and registry bytes; do not reserialize
either string. It requires complete unique local source-link coverage and
reports historical compiler reads and transitive build-input verification
as unverified. The [focused stock acceptance entrypoint](../../../scripts/verify/verify-backup-stock-composition.sh)
builds the real selected CLIs and migrators together, then runs the exact
ignored `stock_core_archive_imports_and_reviews_on_digital_case` integration
test against two independent fixture PostgreSQL 16 clusters. It requires a
fresh Core journal, real archive data and file restoration, and matching
read-only Digital Case pre-import and receipt-bound reviews. Dedicated
targeted CI is pending; no local report alone establishes a physical recovery
result, and this fixture does not issue a signed migration or serving permit.

[Installer CLI 52372034585](https://github.com/RusTokRs/RusTok/actions/runs/52372034585) on `27c25a3` passed all 16 exact targeted invocations and scoped formatting, including actual linked Core offline observation, deterministic exact registry/plan bytes and hashes, real archive reader and migration-name preview, signed target parity, empty registry and unsupported-option refusal, explicit-target descriptor, and stock signed base CLI dispatch. The observed journal is a fixture, not a physical stock capture; standalone observer and combined-command subprocess evidence remain separate.
[Roundtrip 52372034691](https://github.com/RusTokRs/RusTok/actions/runs/52372034691) on `27c25a3` passed all 38 exact targeted invocations and scoped formatting, including actual isolated PostgreSQL and Local Storage forward/retry/partial regressions and stock migration exporter/review. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52372034691/artifacts/18085060075).
