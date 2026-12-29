---
id: doc://docs/verification/README.md
doc_type: current_contract
status: current
owner: platform-verification
canonical_for:
  - verification-map
language: markdown
---

# Verification Plans

This section collects verification plans for the main platform circuits and captures the minimum local verification path for the module system.

## Purpose

- store verification plans in one place;
- separate periodic verification from live/remediation documentation;
- provide a single entry point for targeted and broad runs;
- capture mandatory quality gates for platform modules.

Execution plans and remediation backlogs should not live in this section as an endless task list. Only verification rules, target commands, and links to profile plans remain here.

## Platform backup and restore verification

The [focused stock composition acceptance entrypoint](../../scripts/verify/verify-backup-stock-composition.sh)
is for a dedicated CI job with two isolated PostgreSQL 16 services on
loopback ports 5432/5433, pinned client utilities and the repository Rust
toolchain. It runs four exact source-binder unit regressions and one exact
ignored stock archive integration test, builds only the Core and Digital
Case CLI/migration selections, validates compiled source reports, physically
captures and restores test data/files and compares the actual target's
pre-import and receipt-bound migration reviews. Only its redacted result is
eligible for CI publication. The dedicated job has not yet run; this is not
signed target migration execution, full recovery or serving authorization.
Do not run it on deployed databases.

The existing exact independent operation-ledger PostgreSQL case also checks
the immutable physical target claim: separate concurrent operation IDs
cannot share a target incarnation, exact replay preserves the evidence
timestamp, differently labeled/verified incarnations cannot be reclaimed,
and explicit additive upgrade preserves existing rows or refuses duplicate
history in a disposable independent control database. Missing or wrong-key
claim constraints must fail closed; retention uses a separate real target
OID. [Roundtrip 52493096523](https://github.com/RusTokRs/RusTok/actions/runs/52493096523) on `4e5bbe2` passed all 38 exact checks, including the real independent ledger race, confirmed upgrade CLI and duplicate-history refusal. [Core 52493096131](https://github.com/RusTokRs/RusTok/actions/runs/52493096131) passed seven exact checks and portable graph.

[Platform Backup Core 52091637961](https://github.com/RusTokRs/RusTok/actions/runs/52091637961)
passed both jobs, five targeted invocations and the portable read-port graph.
[Roundtrip 52091637954](https://github.com/RusTokRs/RusTok/actions/runs/52091637954)
at `dceef4ac` passed 29 exact targeted invocations and scoped formatting,
including real independent PostgreSQL catalog GraphQL pagination and stock CLI
with denied credentials/redirects. See the [Backup owner plan](../../crates/modules/rustok-backup/docs/implementation-plan.md).
The [Platform Backup Admin workflow](../../.github/workflows/platform-backup-admin.yml)
targets owner UI cursor/locale/authority behavior, actual compiled Core Admin
registry, portable Leptos compilation and Next catalog contract/shared grid
rendering. On `31ee68c`, [Admin 52101222136](https://github.com/RusTokRs/RusTok/actions/runs/52101222136)
passed the Next job, all five exact Leptos invocations and the two portable
WASM profiles; the final format gate could not run because rustfmt was
missing. [Core 52101222017](https://github.com/RusTokRs/RusTok/actions/runs/52101222017)
and [Roundtrip 52101222035](https://github.com/RusTokRs/RusTok/actions/runs/52101222035)
passed both jobs and 29 exact invocations. The Admin run now installs rustfmt
and calls the reviewed Core browser fixture for two real UI scenarios with
an independently pinned control cluster and 26 verified archive objects
in its catalog. It also exercises the real mounted native function. The
browser test uses CI-only request-scoped host Read ingress; no production
operator credential provisioning or hydrated/standalone document acceptance
is inferred. On `078904d`, [Admin 52106522531](https://github.com/RusTokRs/RusTok/actions/runs/52106522531)
passed both owner jobs including scoped formatting and the actual external
Next browser case. The embedded Leptos case stopped at login before catalog
access. The reviewed Core auth profile passed; the Backup fixture omitted
its explicit tenant ingress header. The corrected fixture runs again in
[Admin 52115344557](https://github.com/RusTokRs/RusTok/actions/runs/52115344557)
on `dd44dfc` passed all jobs, both actual Chromium cases and the final catalog byte-identity check. The embedded CSR and external Next each traversed 25 + 1 real archive rows, returned to the preceding page and refused/removed rows without host Read scope; the separately mounted native overview deny/allow passed. [Redacted outcome](https://github.com/RusTokRs/RusTok/actions/runs/52115344557/artifacts/17980083974). No hydrated or scriptless browser verification is implied. [Roundtrip 52106522489](https://github.com/RusTokRs/RusTok/actions/runs/52106522489)
passed all 29 exact invocations.

The connected schedule management increment adds targeted Manage-only
configuration and revision-CAS verification through the owner GraphQL and
native port, including competing writes, historical replay and actor
substitution refusal. The actual Core schema must deny the mounted
management query and mutation without host scope. Neither API grants
capture/restore authority. [Roundtrip 52117187064](https://github.com/RusTokRs/RusTok/actions/runs/52117187064) on `e9efc3c` passed all 30 exact invocations, including the real PostgreSQL schedule change case, and scoped formatting. [Workflow Quality 52117187083](https://github.com/RusTokRs/RusTok/actions/runs/52117187083) passed. [Core 52117187104](https://github.com/RusTokRs/RusTok/actions/runs/52117187104) passed both jobs (six exact invocations, including the mounted Core denial and owner Manage guard). The connected Leptos and Next schedule forms now consume the owner API, with targeted wire-contract, draft validation, native denial and portable profile checks recorded below. Actual authenticated browser mutation verification extends the catalog profile with two independent enrolled fixture vaults and a distinct Manage credential/actor. Both real clients deny tenant/Read settings and Read mutation, then use the actual owner to persist one revision and lose its response; only the exact UUID/payload retry is allowed. The Leptos mounted native settings/change functions separately deny/allow and replay the already-admitted revision. The final real ledger must contain exactly two revisions, no claim/publication/copy, and an unchanged catalog; the CI evidence is recorded below.

The manual create-now request foundation adds an exact independent PostgreSQL
check of concurrent pending-intent admission, immutable replay,
cancellation, durable expiry and unchanged schedule/catalog, before the
worker claim or connected Create action is admitted. The exact case passed in both [Roundtrip 52122986120](https://github.com/RusTokRs/RusTok/actions/runs/52122986120) and [Roundtrip 52124718130](https://github.com/RusTokRs/RusTok/actions/runs/52124718130).

[Admin 52120431685](https://github.com/RusTokRs/RusTok/actions/runs/52120431685)
on `aa887ae` passed both owner jobs, eight exact Leptos/portable invocations,
CSR/hydrate WASM, four Next owner API/model checks and shared grid rendering,
host typecheck and lint. Roundtrip 52120431544 passed 30 exact checks and
Core 52120431644 passed both jobs. Actual browser schedule mutation acceptance follows. [Admin 52121744273](https://github.com/RusTokRs/RusTok/actions/runs/52121744273)
passed both catalog browser cases but not the schedule cases: the Leptos
harness matched the real denied automatic settings re-observation as its
next explicit Manage read, so the dependent Next case saw revision zero.
The corrected harness requires the denied re-observation and awaits the
editor lease release before subscribing to a fresh Manage request.
[Admin 52130190518](https://github.com/RusTokRs/RusTok/actions/runs/52130190518)
passed both owner jobs and three of four real Chromium cases including
the full Leptos schedule/native replay scenario. Next committed revision 2
but the fixture's raw wire equality omitted Apollo's exact schema
`__typename` metadata. The expected Next receipt and final configuration
now include those type names; both complete receipt equality and the final
independent ledger assertions remain required. [Admin 52137531707](https://github.com/RusTokRs/RusTok/actions/runs/52137531707) on `bf425bd` passed all three jobs and all four real Chromium cases (44.7 seconds). Both clients traversed 26 catalog rows, denied tenant/Read schedule management, committed one exact revision after Manage admission, observed the lost response and repeated only its original request UUID/payload. The mounted native Leptos settings/change routes independently denied unauthorized requests and replayed the exact admitted revision. The separate PostgreSQL ledger contained exactly two Manage-attributed revisions with distinct request IDs, the reviewed UTC times, intervals and vaults, final disabled state, zero claims/publications/copies and an unchanged catalog. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52137531707/artifacts/17989042937). Hydrated/scriptless standalone browser acceptance and production credential provisioning are not inferred.

[Roundtrip 52137531714](https://github.com/RusTokRs/RusTok/actions/runs/52137531714) repeated all 32 exact invocations and scoped formatting, including the actual manual capture/restore with three objects, disabled schedule unchanged and no second claim. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52137531714/artifacts/17987728605).

The shared capture-claim increment requires an explicit independent schema
upgrade and distinct manual versus scheduled origin under one exclusive
lock. A direct contention fixture checks manual/scheduled conflict,
cancellation/expiry after claim refusal, same-attempt replay and preservation
of the scheduled slot. The standalone worker then consumes an actual manual
request with the schedule disabled, using the same fenced archive pipeline.
CI requires the restored later PostgreSQL row and three verified Local Storage
objects, exact publication digest, resumed writers, unchanged disabled schedule,
no repeated capture and a redacted manual-capture receipt.
[Roundtrip 52124718130](https://github.com/RusTokRs/RusTok/actions/runs/52124718130)
on `f290ef9` passed all 32 exact invocations and scoped formatting, including
the physical manual capture/restore and shared claim contention. The published
archive restored three exact objects and the later row; the writer roster
resumed, the disabled schedule stayed unchanged and replay created no second
claim. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52124718130/artifacts/17984040305).
[Core 52124718080](https://github.com/RusTokRs/RusTok/actions/runs/52124718080)
passed both jobs.
No production deployment or connected Create admission is inferred.

Connected manual capture admission adds the exact Manage guard to Core and
three targeted real independent PostgreSQL GraphQL cases to Roundtrip:
pre-upgrade schema refusal before request insertion, exact request/status/
cancel with unchanged schedule/catalog and refusal after claim, and observation
of the actual published manual archive by digest after the physical worker
capture/restore case. The physical fixture now submits the request through the same authenticated owner port and reads its terminal status before checking restored bytes. The fixture opts into its exact enrolled vault only;
no production worker deployment or connected UI action is inferred. Evidence pending.

The manual capture Admin increment adds exact typed status decoder and
presentation-state checks, native absent-scope refusal, and matching Next
wire/model cases. The same browser profile now executes six real Chromium
cases (two catalog, two schedule, two manual). The new cases opt into a
disposable enrolled destination, refuse tenant/Read and revoked Manage,
discard only the admitted request response, replay exactly, explicitly
observe pending status and cancel. The independent ledger must contain two
immutable Manage-attributed intents and cancellations with original
five-minute deadlines; no worker executes, and the schedule/catalog remain
unchanged. Native endpoints independently deny and replay.
[Admin 52153762356](https://github.com/RusTokRs/RusTok/actions/runs/52153762356)
passed all six actual Chromium cases and both owner jobs.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52153762356/artifacts/17995354341).
Actual worker restoration is verified in Roundtrip, not inferred from an
accepted intent.

[Roundtrip 52151303571](https://github.com/RusTokRs/RusTok/actions/runs/52151303571)
on `db022b3` passed 35 targeted invocations with scoped formatting. The
actual connected Manage manual request was consumed by the independent worker,
and isolated restore recovered the later PostgreSQL row and three exact
objects. Status carried the same published digest, writer state resumed,
the disabled schedule remained unchanged and replay did not claim again.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52151303571/artifacts/17993541370).

Stock connected CLI management adds three exact targeted invocations to
Roundtrip: explicit request payload guard, actual authenticated subprocess
manual/schedule management with committed lost-response replay and redacted
errors, and exact published manual status after the physical worker while
new admission is disabled. The owner fixture uses real independent PostgreSQL
and intentionally unusable client DB/runtime configuration. The existing
redirect fixture now also rejects a mutation redirect; no retry or forwarded
credential is allowed. [Roundtrip 52155270763](https://github.com/RusTokRs/RusTok/actions/runs/52155270763)
passed all 38 exact targeted invocations and scoped formatting.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52155270763/artifacts/17993814995).
The existing historical-registration fixture also covers the new immutable
diagnostic archive passport: absent-schema refusal without a catalog row,
explicit upgrade of a populated historical catalog, exact byte-derived
backfill and conflict/immutability refusal. The scheduled and manual actual
archive fixtures compare their registered passport to the verified stream.
[Roundtrip 52159511373](https://github.com/RusTokRs/RusTok/actions/runs/52159511373)
passed all 38 exact invocations and scoped formatting, including extended
historical registration and physical worker checks.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52159511373/artifacts/17995769840).
The connected native registry review extends the same exact real
operator-read fixture for host admission, missing optional/always-on,
additional owners, changed/equal versions, absent passport, missing target
registry, strict decoder and unchanged catalog/schedule. The mounted Core
schema guard covers the new query. [Roundtrip 52162413945](https://github.com/RusTokRs/RusTok/actions/runs/52162413945) on `93c366a` passed all 38 exact targeted invocations and scoped formatting, including the real operator registry review. The first run's fixture expected the wrong internal error code; the canonical error code assertion was corrected without weakening the refusal. [Core 52161648185](https://github.com/RusTokRs/RusTok/actions/runs/52161648185) passed both jobs, including the actual mounted guard. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52162413945/artifacts/17997865363).
[Admin regression 52161648212](https://github.com/RusTokRs/RusTok/actions/runs/52161648212) on `e97d3f7` passed both owner jobs and all six existing Chromium catalog, schedule and manual scenarios (1.3 minutes); the new review field has not yet been connected to the clients. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52161648212/artifacts/18000325644).
This is not actual
migration or restore admission.

The stock connected `backup restore-review` command extends the exact CLI
argument-guard and real owner/independent PostgreSQL subprocess checks. It
must return the same review as the native port for the selected archive,
reject missing archive/passport, invalid digest, credentials, redirects
and forged/omitted response fields, never access local DB or execute
restoration. [Roundtrip 52228747667](https://github.com/RusTokRs/RusTok/actions/runs/52228747667) on `8e506f9` passed all 38 exact targeted invocations and scoped formatting, including stock CLI native parity, distinct missing archive/passport errors, redirect and malformed-response refusal without output. [Core 52228747895](https://github.com/RusTokRs/RusTok/actions/runs/52228747895) passed both jobs. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52228747667/artifacts/18024480135).

The [Platform Backup Roundtrip workflow](../../.github/workflows/platform-backup-roundtrip.yml)
runs exact archive/refusal and module composition preview controls and the real isolated PostgreSQL +
Local Storage roundtrip (two disposable PostgreSQL 16 clusters, synthetic
data and actual file bytes). It requires verified referenced objects,
non-overwriting capture and restore, corrupted archive refusal, preserved
post-capture source state, restored foreign key/RLS policy metadata,
restricted database connection and measured capture/restore duration. It
retains redacted JSON evidence only. Format 2 also checks missing module
membership, disabled defaults, declaration drift and unknown versions without
authorizing restore. See the
[archive owner contract](../../crates/utils/rustok-backup-archive/README.md#verification-boundary).
[Run 51952040749](https://github.com/RusTokRs/RusTok/actions/runs/51952040749)
on `b1848448` passed all five exact invocations and scoped formatting. It
verified an actual 5,829-byte database dump and 8,388,645 Storage bytes,
8,400,384 archive bytes, 120 ms capture and 256 ms isolated restore on two
separate disposable PostgreSQL 16 clusters. Both restores retained the same
snapshot; the post-capture source receipt remained absent from the restored
copy. The existing database/archive and unauthorized CONNECT denial were
verified. This is a primitive smoke, not a coordinated backup of a running
installation, deployment RPO/RTO target or full platform disaster recovery.

[Format 2 run 51956272242](https://github.com/RusTokRs/RusTok/actions/runs/51956272242)
on `b5370048` passed seven exact unit invocations, the actual isolated
roundtrip and scoped formatting. It proved source inventory persistence,
missing/default-disabled/additional module diagnostics and no restore
authority from the preview. The fixture restored two new databases, verified
three Storage objects totaling 8,388,645 bytes against database references,
and excluded the post-capture source receipt. The run captured 8,400,896
archive bytes in 68 ms and restored in 141 ms; see the
[redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51956272242/artifacts/17915217062).
Format 3 adds a bounded source journal, restored journal equality and
read-only comparison with the declared target migration inventory.
[Run 51961617331](https://github.com/RusTokRs/RusTok/actions/runs/51961617331)
on `3395e491` passed nine exact unit invocations, the physical roundtrip
and scoped formatting. Both independently restored journals matched the
two captured rows; a later source migration was excluded. No archive was
published without a source journal, and mismatched journal claims failed
after isolated import without a success receipt. The newer declared
inventory preview authorized neither DDL nor restore. See the
[redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51961617331/artifacts/17917029234).
Optional source/target registry and bound migration source reports add
read-only drift diagnostics and coverage of report binding.
[Run 51963087598](https://github.com/RusTokRs/RusTok/actions/runs/51963087598)
on `985df3a4` passed eleven exact unit invocations, physical roundtrip
and scoped formatting. Synthetic registry/source reports projected three
module versions and two applied migration identities without private
fields, diagnosed changed version/contributor/local source and refused
inconsistent report metadata. The real restored journals and object hashes
still matched. See [redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51963087598/artifacts/17917867928).
A second exact physical fixture uses the neutral migration composer's
actual bounded StepRunner after restoring an older archive onto a newer
synthetic module superset. It checks the non-prefix rejection, rollback,
retry, backfill, extra-owner initialization and unchanged source.
[Run 51964442220](https://github.com/RusTokRs/RusTok/actions/runs/51964442220)
on `63de8306` passed eleven exact unit invocations, both physical fixtures
and scoped formatting. Two source migrations became four on a three-owner
target, with rollback and no-op phase replay verified. The actual runner
refused interleaved history. The preview produces no execution authority;
see the [redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51964442220/artifacts/17918816519).
Authenticated installed module/data-owner identity,
full applied-code identity and verified forward
migration compatibility on independently admitted target compositions and
effective tenant-state verification remain separate required gates. The
[explicit partial restore contract](../../DECISIONS/2026-12-26-explicit-partial-backup-restore.md)
also requires named optional-owner exception, preserved data/history,
separate partial outcome and refusal of unsafe serving. The isolated
partial import CLI and fixture cover exact archive/target/exclusion
acknowledgement, retained and empty custom-owner data, preserved journal
and no serving authority. [Run 51966820802](https://github.com/RusTokRs/RusTok/actions/runs/51966820802)
on `26bf1484` passed twelve exact unit invocations, both physical fixtures
and formatting; partial imports preserved one and zero custom rows, both
journals and staged objects, refused stale acknowledgement before database
creation and denied unauthorized CONNECT. The [restored journal phase](../../DECISIONS/2026-12-26-restored-journal-migration-phase.md)
adds a distinct typed isolated execution boundary. The physical backup
fixture now tests canonical planning and execution on the excluded-owner
journal with interleaved active steps, exact replay and unchanged captured
timestamps. [Run 51969143925](https://github.com/RusTokRs/RusTok/actions/runs/51969143925)
on `b037b4f8` passed twelve exact unit invocations, both physical fixtures
and scoped formatting. One excluded journal row was retained, two active
steps committed, the terminal journal had four rows, original timestamps
and owner data survived, failure/restart resumed an exact boundary and replay
was a no-op. Wrong owner/target/steps/timestamp and unmet prerequisite were
refused; ordinary prefix rejection remains.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51969143925/artifacts/17919698733).
The isolated CLI handoff adds exact request/acknowledgement and compiled
inventory checks. [Run 51970685540](https://github.com/RusTokRs/RusTok/actions/runs/51970685540)
on `21967c28` passed twelve exact unit invocations, both physical fixtures,
scoped formatting and the stock composition-base binary compile check.
The real handoff and shared adapter exercised synthetic owners, refused
changed acknowledgement/inventory/marker and preserved exact rollback,
resume and replay. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51970685540/artifacts/17920792793).
Changed installation composition/layout markers are explicitly refused
pending [separate rebinding admission](../../DECISIONS/2026-12-26-restored-journal-migration-phase.md#standard-composition-change-and-layout-admission).
The new read-only classification separates Standard scope changes from
layout changes, refuses malformed/ambiguous reserved identities and the
canonical planner checks platform ownership. [Run 51975747318](https://github.com/RusTokRs/RusTok/actions/runs/51975747318)
on `e8ef75ba` passed thirteen exact unit invocations, both physical fixtures,
scoped formatting and stock composition-base CLI compilation.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51975747318/artifacts/17922234112).
The full reviewed import mode also binds exact archive/target/mode and
requires all source modules. Its same-runner interleaved superset and
receipt redirection refusals passed in
[run 51979751467](https://github.com/RusTokRs/RusTok/actions/runs/51979751467)
on `6f4d2733` with fourteen exact unit invocations, both physical fixtures,
scoped formatting and stock composition-base CLI compilation.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51979751467/artifacts/17924547461).
The installer read-only target inspection now joins the signed release,
linked composition and linked canonical migration digest with the reviewed
digest. [Installer CLI run 51981334643](https://github.com/RusTokRs/RusTok/actions/runs/51981334643)
passed sixteen exact invocations, stock Core CLI inspection with a
deliberately unusable database URL, and formatting.
[Archive regression 51981334633](https://github.com/RusTokRs/RusTok/actions/runs/51981334633)
also passed sixteen targeted invocations and stock migrator compilation.
Reviewed import now requires current PostgreSQL primary/catalog observation,
binds the cluster system identifier and database OID, and the locked
migration session rechecks both. [Run 51985886227](https://github.com/RusTokRs/RusTok/actions/runs/51985886227)
on `d92e15fd` passed fifteen exact unit invocations, both physical fixtures,
formatting and stock CLI compilation.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51985886227/artifacts/17926916364).
Changed Standard scope now has a read-only reviewed archive handoff and
linked inventory planner that retains original binding, defers target
marker and refuses dependencies on it; no database is connected. [Run 51987664635](https://github.com/RusTokRs/RusTok/actions/runs/51987664635)
on `a1ab15e0` passed fifteen exact unit invocations, both physical fixtures,
formatting and real stock CLI/exporter review without database access.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51987664635/artifacts/17928260467).
The dedicated signed Standard scope execution path now verifies the
independently provisioned authority, exact request/evidence and bounded
validity. [Run 51989425801](https://github.com/RusTokRs/RusTok/actions/runs/51989425801)
on `d6b8901c` passed fifteen exact unit invocations, both physical fixtures,
stock CLI checks and formatting. Real signed synthetic isolated execution
committed only data steps, refused untrusted/stale/modified authority,
preserved exact history and resumed/no-op replayed.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51989425801/artifacts/17927718999).
The terminal receipt now observes exact journal rows under the same lock,
binds them to signed authorization and target, and publishes a new
private file without overwriting. [Run 51991354474](https://github.com/RusTokRs/RusTok/actions/runs/51991354474)
on `ebd93a8a` passed fifteen exact unit invocations, both physical fixtures,
stock Core CLI checks and formatting. The signed fixture verified terminal
replay, exact captured timestamps, partial/tampered receipt refusal and
no-clobber publication. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51991354474/artifacts/17928868771).
Authenticated owner-aware execution admission and partial serving are open.
The separate `verify-standard-scope-completion` command verifies the
historical signed request and exact live journal under the migration fence
in a read-only repeatable-read transaction; it never applies migrations.
Concurrent writer, foreign identity, internally rehashed forged timestamp
and live journal drift refusals passed [Run 51993308434](https://github.com/RusTokRs/RusTok/actions/runs/51993308434)
on `4a9b5b76`, with fifteen exact unit invocations, both physical fixtures,
stock CLI checks and formatting. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51993308434/artifacts/17929738571).
The separate `verify-local-storage` command checks the exact archive digest,
private existing root, complete file/directory set and all object hashes
without writes. The targeted isolated roundtrip covers same-size corruption,
extra/missing entries, symlink/hardlink and missing-root refusal. [Run 51994478194](https://github.com/RusTokRs/RusTok/actions/runs/51994478194)
on `de835dc6` passed fifteen exact unit invocations, both physical fixtures,
stock CLI and formatting. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51994478194/artifacts/17930296160).
The read-only `observe-standard-scope-schema` and
`verify-standard-scope-schema` commands bind independent schema evidence
to the signed permit and exact linked inventory, then compare actual
schema-only definitions and trigger/index state together with the live
journal under the migration fence. [Run 51995770883](https://github.com/RusTokRs/RusTok/actions/runs/51995770883)
on `99c1311d` passed fifteen exact unit invocations, both physical fixtures,
stock CLI and formatting; NOT NULL drift with unchanged journal was denied.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51995770883/artifacts/17930212719).
Media's owner-local `media verify-references` diagnostic enumerates
requested-tenant Ready blobs and active asset links from the database
instead of Storage LIST, reads bodies and compares size/hash, reports
missing references and unconfirmed PUTs, and never repairs data.
[Run 51997846761](https://github.com/RusTokRs/RusTok/actions/runs/51997846761) on `85aad2ec`
passed the exact PostgreSQL 16 Media lifecycle test (two tenants, missing/
corrupt object, invalid active link and no repair), exact CLI option test
and seventeen preceding archive/migration checks.
Translation's owner-local offline reference diagnostic now checks published
interchange documents, acknowledged fenced zero markers or legacy absence,
and refuses unresolved lifecycle states from the actual database rows.
[Run 51999524233](https://github.com/RusTokRs/RusTok/actions/runs/51999524233) on `63b97123`
passed the exact PostgreSQL 16 Translation owner test and real offline CLI
including missing/corrupt published document, unresolved publication and
missing acknowledged zero marker, plus nineteen preceding targeted tests.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51999524233/artifacts/17932541913).
The combined `verify-standard-scope-recovery` command checks the supplied
owner/tenant roster against exact physical target, terminal journal and
archive/root evidence, then re-observes the live journal and signed-reference
schema. It refuses missing/duplicate/foreign/failed reports. [Run 52002944410](https://github.com/RusTokRs/RusTok/actions/runs/52002944410)
on `0830b083` passed twenty targeted tests, real owner PostgreSQL observations,
physical coverage refusals, stock CLI checks, async library restore and
verification. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52002944410/artifacts/17933761706).
The combined command now requires an independent current signed attestation
binding the exact coverage bundle, execution/completion/schema evidence
and separately configured verification key and policy revision. Targeted
CI evidence: [Run 52004750002](https://github.com/RusTokRs/RusTok/actions/runs/52004750002) on `4e5bb099` passed twenty
targeted invocations, separate signature/key/policy/expiry/roster refusal
and live schema recheck. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52004750002/artifacts/17934676794).
The Backup owner's independent PostgreSQL operation journal now stores
immutable Reviewed/Migrated/Verified checkpoints with exact retry and
physical control database pin. The signed execution and combined verification
CLI require this ledger before successful checkpoint completion. [Run 52008424888](https://github.com/RusTokRs/RusTok/actions/runs/52008424888) passed 21 targeted invocations and scoped formatting, including the actual third-cluster recovery and concurrent conflict/replay checks. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52008424888/artifacts/17934694816).
The additive Backup catalog indexes only integrity-verified exact archive bytes. [Run 52013775613](https://github.com/RusTokRs/RusTok/actions/runs/52013775613) on `c6999da2` passed 21 targeted invocations and formatting, including actual archive registration, invalid input refusal, exact replay, distinct valid byte streams, pagination, immutable records and stock CLI lookup/list. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52013775613/artifacts/17937003583). Issuer, revocation, rollback protection,
full tenant/owner coverage, effects and serving admission remain open.
The optional local Backup vault adapter adds explicitly enrolled private
root binding, create-only archive copies and live readback before durable
copy registration. Actual copy, orphan reconciliation and conflict/missing
refusal passed [Run 52018734407](https://github.com/RusTokRs/RusTok/actions/runs/52018734407) on `6099701a` (21 targeted invocations and scoped formatting). [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52018734407/artifacts/17939564202). Remote storage and retention execution remain open.
Backup manual holds and separate immutable release receipts plus the bounded
read-only retention review now protect active holds, journal references,
registration age and the newest historically recorded managed copies.
[Run 52058458408](https://github.com/RusTokRs/RusTok/actions/runs/52058458408) on `5d3a8e63` passed all 22 targeted invocations and scoped formatting. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52058458408/artifacts/17954973371). No removal or current authority implied.
Independent schedule revisions and per-slot claims now record UTC interval
configuration, revision CAS, no automatic replay and explicit abandonment.
The one-shot quiesced adapter now connects an exclusive due slot to actual
PostgreSQL + Storage capture and terminal vault publication after readback.
[Run 52067350241](https://github.com/RusTokRs/RusTok/actions/runs/52067350241) on `8989e5b3` passed all 24 exact targeted invocations and scoped formatting. The independent PostgreSQL schedule fixture verified concurrent claims, revision conflict refusal and restart replay. The one-shot fixture refused a substituted source identity, captured the actual PostgreSQL dump and staged Storage object, verified its durable vault copy and immutable publication, replayed the receipt without a second capture, refused another claim for the same slot and refused to silently recreate a missing published copy. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52067350241/artifacts/17959164923). Automatic fencing and runtime remain open.
The due-capture adapter now constructs private Local Storage staging from a
pinned complete physical tree and refuses observed source drift, links or
unsafe entries. [Run 52071281207](https://github.com/RusTokRs/RusTok/actions/runs/52071281207) on `7f7fedd` passed all 25 exact targeted invocations and scoped formatting. Exact Local Storage staging accepted regular and zero-length files, refused wrong root, symlinks, hardlinks, hidden entries and observed same-length change; the scheduled PostgreSQL capture copied the real pinned root without a caller object list and independently matched the archived keys and bytes against that root. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52071281207/artifacts/17959974142). Owner and external Storage completeness are not inferred.
The native path now holds an actual PostgreSQL table-write fence through staging
and database capture, with bounded wait and verified release.
[Run 52073085894](https://github.com/RusTokRs/RusTok/actions/runs/52073085894) on `deda7cbc` passed 26 exact targeted invocations and scoped formatting. The actual PostgreSQL capture held the fence; an independent writer was blocked, reads remained available, existing contention refused within the bounded wait and rollback/session exit released the locks. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52073085894/artifacts/17962150340). Global writer and external effects remain separate.
Explicit local Docker managed capture now records exact writer intent, observed
clean stop and resumption. [Run 52075225629](https://github.com/RusTokRs/RusTok/actions/runs/52075225629) on `04dff628` passed all 26 exact targeted invocations and scoped formatting. The disposable Docker fixture stopped the initially running container, retained the previously created/stopped container, captured the actual PostgreSQL + Local Storage bytes and resumed only the original running writer with durable stop/resume checkpoints. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52075225629/artifacts/17962561563).
Explicit interrupted-writer reconciliation now records actor and observed
original running/stopped state, blocks concurrent operation and permits
abandonment without successful publication. [Run 52078878572](https://github.com/RusTokRs/RusTok/actions/runs/52078878572) on `24c87420` passed all 26 exact targeted invocations and scoped formatting. The real disposable Docker fixture interrupted after clean stop and before the drain checkpoint, refused concurrent reconciliation and premature abandonment, restored only the original running writer, retained the stopped writer, replayed the immutable observation without a second start and refused successful publication before explicit abandonment. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52078878572/artifacts/17963579697).
Standalone managed schedule worker now consumes the database due-slot
contract and preserves the in-flight capture on cooperative shutdown.
[Run 52081093376](https://github.com/RusTokRs/RusTok/actions/runs/52081093376) on `73f3e978` passed all 26 exact targeted invocations and scoped formatting. The real standalone worker waited on the database clock, acquired the due claim, received SIGTERM while the claim was outstanding and completed archive publication and writer resumption before exiting successfully. Idle and blocked ticks accepted deliberately invalid source configuration without invoking capture. [Redacted roundtrip evidence](https://github.com/RusTokRs/RusTok/actions/runs/52081093376/artifacts/17965096807).

The same exact scheduled capture CI fixture now also requires a cold restore
of its byte-identical published archive into a newer synthetic composition,
with the original vault copy absent and both disposable source and control
databases refusing connections. The new target must preserve historical
journal rows and object hashes, apply only the two reviewed new migrations,
and exclude later source data and objects. The original source and control
publication must survive unchanged. [Roundtrip 52116387575](https://github.com/RusTokRs/RusTok/actions/runs/52116387575) on `88e5dbb` passed all 29 exact invocations and scoped formatting, including the cold-restore receipt (2 captured journal rows, 4 restored rows, 2 verified objects, unchanged original publication and source, no serving authority). [Roundtrip 52117187064](https://github.com/RusTokRs/RusTok/actions/runs/52117187064) on `e9efc3c` repeated the same successful proof among all 30 exact invocations. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52117187064/artifacts/17978893873). This does not authorize serving, cutover or production recovery.

Required Backup registration and independent health evidence:
[Platform Backup Core run 52084753845](https://github.com/RusTokRs/RusTok/actions/runs/52084753845)
on `97c86f943` passed three exact invocations, including the compiled
mandatory module, tenant toggle and manifest membership refusals and
Core/Digital Case composition. [Platform Backup Roundtrip run 52084753971](https://github.com/RusTokRs/RusTok/actions/runs/52084753971)
on the same commit passed all 26 exact invocations and scoped formatting;
the real independent PostgreSQL health probe accepted initialized schema
and rejected a substituted physical pin. This proves neither live worker
availability nor actual recovery/serving authorization.

## Main Documents

- [Summary Verification Plan](./PLATFORM_VERIFICATION_PLAN.md)
- [Foundation Layer Verification](./platform-foundation-verification-plan.md)
- [API Surface Verification](./platform-api-surfaces-verification-plan.md)
- [Frontend Surface Verification](./platform-frontend-surfaces-verification-plan.md)
- [Quality and Operational Readiness Verification](./platform-quality-operations-verification-plan.md)
  (including Docs quality gates baseline per DOC-07)
- [Core Integrity Verification](./platform-core-integrity-verification-plan.md)
- [RBAC, Server and Runtime Module Verification](./rbac-server-modules-verification-plan.md)
- [Leptos Library Verification](./leptos-libraries-verification-plan.md)

## Inventory reservation adoption

The [Commerce handoff record](../../crates/modules/rustok-commerce/docs/implementation-plan.md#inventory-adoption-source-evidence)
and [Inventory owner plan](../../crates/modules/rustok-inventory/docs/implementation-plan.md#reservation-adoption-into-order-2026-10-31-source-work)
separate source verification from Rust/SQL/contention/mounted/remote evidence.
Read-only source/contract checks (not tests or owner execution):

```bash
node scripts/verify/verify-commerce-checkout-inventory-adoption.mjs
node scripts/verify/verify-commerce-checkout-completion-cutover.mjs
node scripts/verify/verify-checkout-execution-admission-contract.mjs
node scripts/verify/verify-checkout-operation-event-contract.mjs
node scripts/verify/verify-inventory-reservation-owner-context.mjs
node scripts/verify/verify-inventory-reservation-local-context.mjs
node scripts/verify/verify-ecommerce-fba-registries.mjs
node scripts/verify/verify-ecommerce-fba-contract-evidence.mjs
```

Maintainer-run regression sources; **not executed by this continuation**:

```bash
cargo test -p rustok-inventory --lib
cargo test -p rustok-commerce --lib
cargo test -p rustok-commerce --test inventory_service_test
cargo test -p rustok-commerce --test checkout_service_test
node --test scripts/verify/verify-commerce-checkout-inventory-adoption.test.mjs
```

Adoption uses the same selected identity capability as reserve. Whole owner binding validation
precedes mutation, complete response correlation precedes the separate Commerce journal, and
unverified false advice parks for reconciliation instead of authorizing compensation. Static
matrix/smoke declarations remain runtime-pending; no readiness or full downstream convergence
is inferred from these checks.

## Product downstream SKU contracts

The bounded Product step-8 contract and its unexecuted release work are tracked in the
[Commerce plan](../../crates/modules/rustok-commerce/docs/implementation-plan.md#product-downstream-continuation-2026-10-30)
and the [unified-axis ADR](../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#10e-downstream-sku-contracts-2026-10-30).
These read-only source guards check actual owner call sites, shared UUID/quantity/fulfillment
preconditions and admitted Inventory entry routing; they are not Rust, SQL or runtime proof:

```bash
node scripts/verify/verify-commerce-checkout-plan-product-projection-context.mjs
node scripts/verify/verify-commerce-checkout-plan-inventory-context.mjs
node scripts/verify/verify-commerce-checkout-plan-marketplace-snapshot-context.mjs
node scripts/verify/verify-commerce-fulfillment-requirement-boundary.mjs
node scripts/verify/verify-inventory-reservation-owner-context.mjs
node scripts/verify/verify-inventory-reservation-local-context.mjs
node scripts/verify/verify-inventory-port-diagnostic-safety.mjs
node scripts/verify/verify-pricing-product-identity-context.mjs
```

Maintainer-run regression targets (not executed by this source continuation):

```bash
node --test scripts/verify/verify-commerce-checkout-plan-product-projection-context.test.mjs
node --test scripts/verify/verify-pricing-product-identity-context.test.mjs
cargo test -p rustok-product --lib variant_identity_read_port
cargo test -p rustok-pricing --lib product_identity_tests
cargo test -p rustok-channel --lib
cargo test -p rustok-inventory --lib
cargo test -p rustok-commerce --lib
cargo test -p rustok-commerce --test inventory_service_test
```

The targeted follow-up [review](../../crates/modules/rustok-commerce/docs/implementation-plan.md#targeted-pricing-review-2026-10-30)
found two compilation defects missed by syntax/arity checks (optional locale and an aliased
factory) plus Cart scope/context/retryability bugs. The shared Cart quote adapter and its
regressions are source corrections, not compiler or runtime evidence. Include the actual
mounted paths in read-only review:

```bash
node scripts/verify/verify-commerce-graphql-reprice-typed-error.mjs
node scripts/verify/verify-commerce-storefront-checkout-runtime-error-safety.mjs
node scripts/verify/verify-commerce-storefront-staged-checkout-cutover.mjs
node scripts/verify/verify-commerce-storefront-cart-http-error-safety.mjs
```

The Pricing identity guard checks selected-capability capture at actual composition roots,
required tenant/SKU response correlation, one admitted facade and bounded waiting. Its companion
and Rust cases are source only: the external fixture deliberately has no Product storage, but
no real remote adapter is executed. Missing capability and external SKU write/preview are explicit
non-retryable refusals, not a native fallback or eligibility/reservation proof. The
[Pricing plan](../../crates/modules/rustok-pricing/docs/implementation-plan.md) records the API
changes and remaining write/CAS/receipt work.

Commerce has `autotests = false`; the channel-allocation persistence file is included by the
registered `inventory_service_test` target. New source fixtures cannot certify selected remote
providers, PostgreSQL/SQLite concurrency, current-policy races, deadline cancellation, immutable
recovery, shipment/return/cancellation stock effects, event/outbox/Index convergence or mounted
Next/Leptos/native/GraphQL auth/tenant/channel/locale behavior. Those require real compile,
database, integration and mounted release gates. The architecture dependency guard requires
`cargo metadata`; absent Cargo is a blocked check, not a passing architecture result.

## Canonical HTTP retry-advice continuation

The [owning HTTP contract](../../crates/libs/rustok-web/CRATE_API.md) and
[Commerce handoff](../../crates/modules/rustok-commerce/docs/implementation-plan.md#canonical-http-retry-advice-2026-10-30)
record exact optional owner advice, its actual serializers/OpenAPI references and the live
Next Admin REST consumer. The existing read-only source gate now pins 32 forwarding points in
31 mapper scopes and the canonical body/schema/client path; it is not behavioral proof:

```bash
node scripts/verify/verify-api-surface-contract.mjs
```

Maintainer-run regression targets below are documented but **not executed** by this continuation:

```bash
cargo test -p rustok-web --lib
cargo test -p rustok-server --lib error::tests
cargo test -p rustok-server --test commerce_openapi_contract
node --experimental-strip-types --test apps/next-admin/src/shared/api/http.test.mjs
```

Eight new Rust test functions and eleven MJS test functions cover false/true/unknown/invalid
metadata, unchanged status/redaction, strict optional JSON/schema shape, host delegation and
bounded UTF-8/body/deadline/cancellation behavior. Rust compilation, generated OpenAPI output,
mounted/native/browser/remote IO, SQL and concurrency evidence remain maintainer-run work.
No audit cursor/readiness is advanced and no new write replay or idempotency policy is introduced.

## Cart priced-write continuation

The [Cart owner plan](../../crates/modules/rustok-cart/docs/implementation-plan.md#priced-quantity-adoption-2026-10-30)
and [Commerce handoff](../../crates/modules/rustok-commerce/docs/implementation-plan.md#cart-quantity-adoption-2026-10-30)
distinguish source adoption from compiled/runtime readiness. Read-only source entrypoints:

```bash
node scripts/verify/verify-cart-priced-write-context.mjs
node scripts/verify/verify-cart-storefront-native-error-safety.mjs
node scripts/verify/verify-commerce-graphql-cart-owner-context.mjs
node scripts/verify/verify-commerce-storefront-cart-http-error-safety.mjs
```

The following regression commands are **maintainer-run, not executed** by this continuation:

```bash
cargo test -p rustok-cart --test cart_service_test
cargo test -p rustok-cart --lib pricing_context_guard
cargo test -p rustok-cart --lib services::cart::pricing
cargo test -p rustok-commerce --lib storefront_cart_runtime::inventory_tests
node --test scripts/verify/verify-cart-priced-write-context.test.mjs
node --test scripts/verify/lib/rust-public-surface.test.mjs
node --test scripts/verify/verify-pricing-product-identity-context.test.mjs
```

Fourteen new Rust regression functions, nine Cart MJS guard-regression functions and three shared
public-surface MJS regression functions remain unrun.
Source assertions cover original observation retention, exact tier quantity, checked replacement
stock demand, atomic batch refusal, purpose-limited removal/oversized-cart cleanup and all three
adapter paths. They are not Rust compilation, generated schema, database/locking/concurrency,
native/browser/remote execution, durable replay or downstream event/outbox proof. No audit or
readiness label is advanced. The broader FBA registry gate and architecture/dependency checks
must be reported independently, including pre-existing module drift or unavailable Cargo.

## Cart atomic context Pricing continuation

The [Cart owner record](../../crates/modules/rustok-cart/docs/implementation-plan.md#atomic-context-pricing-adoption-2026-10-31)
and [Commerce handoff](../../crates/modules/rustok-commerce/docs/implementation-plan.md#atomic-cart-context-adoption-2026-10-31)
distinguish source-only implementation from compilation/SQL/runtime proof.

Read-only source entrypoint (does not import or run regression companions):

```bash
node scripts/verify/verify-cart-context-pricing-atomicity.mjs
```

It checks one neutral guarded owner command, original-versus-target observation ordering, exact
complete adoption, expected-parent/per-line quantity grouping, dedup/chunk/correlation, inherited
batch deadline, no fallback, all actual REST/GQL/native handoffs, null/group semantics and frozen
recovery. Related source gates retain owner error context and existing public envelopes. Lexical
checks and WASM formatting cannot establish Rust types/lifetimes/features or runtime behavior.

Maintainer-run regression commands, **not executed** by this continuation:

```bash
cargo test -p rustok-cart --test cart_service_test
cargo test -p rustok-commerce --lib storefront_checkout_pricing
cargo test -p rustok-commerce --lib diagnostic_tests
cargo test -p rustok-commerce --lib scalar_shipping_clear_does_not_resurrect
cargo test -p rustok-commerce --test context_service_test
cargo test -p rustok-commerce --test checkout_service_test direct_checkout_recovers_locked
node --test scripts/verify/verify-cart-context-pricing-atomicity.test.mjs
```

Twenty new Rust and eight new MJS regression functions are unrun. Focused cases cover committed
context+prices, refusal/rollback after partial transactional work, stale/purpose/locked fencing,
price scope/coverage, source capability/correlation, per-line tiers/dedup/chunk limits, one deadline,
country membership, shipping clears/overlap, fixed-point bounds and private diagnostic redaction.
Cargo/rustc remain unavailable. No generated transport, real SQL rollback/contention, mounted auth/
cookie transition, browser/native/remote provider, receipt/outbox or downstream convergence gate
is promoted. The remediation gate was attempted without bypass flags and rejects quoted Rust-file
inclusion source markers/documentation in the cumulative diff; the architecture guard separately
fails because Cargo is absent. These are blockers, not passes; the [owner source-check record](../../crates/modules/rustok-cart/docs/implementation-plan.md#executed-scoped-context-source-evidence)
retains the exact scope and limits. The canonical documentation gate was also attempted and fails
on wider ADR-registry/topology/missing-link drift outside this context slice; the 336 scoped local
links and 24 new source-heading references resolve. Neither global governance gate is called passed.

## Independent Rust, dependency and workflow checks

RusToK uses established tools independently; Doctor supplements them with
repository-specific checks rather than replacing their analyses. The central
[CI workflow](../../.github/workflows/ci.yml) preserves separate formatting,
Clippy, compile, documentation, test/coverage, dependency, workflow and
Doctor jobs. The full aggregate `CI Success` still requires every job,
including formatting and workflow quality through reusable workflows; a
successful quick run is not full CI evidence. Full CI runs by manual
dispatch and twice daily on the current default-branch snapshot (04:37 and
16:37 UTC), not automatically on direct push or PR. Independent quick
workflows run on relevant main-branch and PR file changes or manual dispatch:

- [Rust Formatting](../../.github/workflows/rust-format.yml): workspace
  manifest parsing and rustfmt for Rust, Cargo and toolchain/format config changes.
- [Workflow Quality](../../.github/workflows/workflow-quality.yml): action pins,
  verifier unit tests and actionlint when workflows, verifier or root package
  scripts change.

The same jobs run within full CI through `workflow_call`, without duplicating
their commands. [Doctor Acceptance](../../.github/workflows/doctor-acceptance.yml)
can also be dispatched independently (Actions → RusToK Doctor Acceptance
→ Run workflow, main). It runs scoped format and strict Clippy checks,
the complete locked Doctor package tests, the observation-only selected
repository corpus on main, and the PR-base selector tests; it records the
exact revision and reconciled rule inventory in the job summary and saves
the catalog coverage JSON artifact. It does not start the rest of platform
CI. Full CI calls the same workflow and still requires its success, but
skips the duplicate scoped format/Clippy checks because its workspace
jobs already run them. The standalone workflow
also runs when its own definition changes on main, not on ordinary source
pushes or PRs. The focused
[Doctor PR Hygiene](../../.github/workflows/doctor-pr.yml) gate remains
separate and only evaluates new findings on relevant Rust/manifest PRs;
the full Doctor test suite is not repeated on the PR gate.
[Repository Hardening](../../.github/workflows/hardening-gates.yml),
[Ecommerce Hardening](../../.github/workflows/ecommerce-hardening.yml),
[Browser E2E](../../.github/workflows/browser-e2e.yml) and
[Rust-hosted Browser Smoke](../../.github/workflows/rust-host-browser-smoke.yml)
run only by manual dispatch or on staggered daily UTC schedules (04:57,
05:07, 05:17 and 05:37 respectively). Browser E2E also has a `demo_only`
manual input for the independent Next production home/Blog/Forum fixture smoke;
main pushes limited to the workflow or that smoke harness run only the demo job.
Neither runs the broad matrix or admits deployed runtime evidence.
[Tenant Isolation Smoke](../../.github/workflows/tenant-isolation-smoke.yml)
uses the existing Rust-host reusable suite manually or at 06:07 UTC.
[Xtask Browser Profile](../../.github/workflows/xtask-browser-profile.yml)
uses the same reusable fixture lifecycle with explicit Core client/case
pairs. It first verifies both exact CLI plans, then runs separate job-local
PostgreSQL/host fixtures: embedded Leptos Admin authentication, or external
Next Admin two-tab session recovery with the embedded surfaces omitted.
Each invocation runs one named real-browser case. The external Next job in
[run 51851591118](https://github.com/RusTokRs/RusTok/actions/runs/51851591118)
passed the exact two-tab response-loss and confirmed logout case
(1 passed, 0 failed, 0 skipped) on `16cb7af`; the separate embedded Leptos
job in the same run also passed its exact authentication case (1 passed,
0 failed, 0 skipped). [Run 51857757101](https://github.com/RusTokRs/RusTok/actions/runs/51857757101)
repeated both exact browser cases on `e4b60fc`, one passing case and zero
failures/skips for each client. The broad Rust-host suite
remains a separate scheduled/manual workflow; no installed production release
is implied. [Next Admin Logout Cookie](../../.github/workflows/next-admin-logout-cookie.yml)
checks the exact host cookie-expiration staging boundary using locked Next
classes, then reuses only the Core external Next Admin recovery case. It
does not run the Leptos or broader browser matrix. Required repository
ruleset and migration-approval evaluators are unchanged.

[Xtask Isolated Build Cost](../../.github/workflows/xtask-isolated-build-cost.yml)
is an independent targeted workflow (own file changes or manual dispatch).
It measures the reviewed Accounting unit case in a fresh target directory,
an unchanged repeat, and an incremental-enabled owner comment edit on one
disposable Linux runner, restoring the source afterwards. The artifact
separates observed Cargo package/feature/freshness records from the resolved
graph and reports elapsed/CPU time and GNU time maximum RSS; these are not
aggregate process-tree memory, compiler internals or evidence of a full
platform speedup. See the
[owner plan](../../xtask/docs/implementation-plan.md#isolated-module-checks)
for exact prerequisites and pending comparative profiles.
[Xtask Blog Check Evidence](../../.github/workflows/xtask-blog-check-evidence.yml)
observes the three planned Blog backend/Admin/Storefront package checks
separately, with a fresh target, locked graph and shared normalized Cargo
artifact reader. The workflow refuses platform hosts and sibling UI
packages, and never executes the default plan's library tests. The Storefront
job separately executes only three named routing unit cases with no default
features. [Run 51851355908](https://github.com/RusTokRs/RusTok/actions/runs/51851355908)
passed all three independent package checks and the three exact Storefront
routing cases on `06e2535`. The default-feature host-target checks themselves
are not linked binaries, WASM or mounted client evidence. The separate
[mounted native Content storefront fixture](https://github.com/RusTokRs/RusTok/actions/runs/51851355758)
passed with demo off/on at that revision.

[Digital Case Query Budget](../../.github/workflows/digital-case-query-budget.yml)
runs one exact read-budget regression per backend (SQLite and disposable
PostgreSQL) in each of Digital Keys and Accounting. It compares a one-row inventory with a full 100-row page and
the corresponding two or 200 distinct journal references. Real SeaORM
callbacks record only bounded query counts, errors and timings.
[Run 51858474911](https://github.com/RusTokRs/RusTok/actions/runs/51858474911)
passed both exact SQLite cases on `74b6ae5`: one successful query on every first
and repeat read, for one and 100 rows or two and 200 journal links. This is
owner-service evidence. PostgreSQL verification uses a fresh fixed CI-only
loopback database with explicit fixture opt-in.
[Run 51860562494](https://github.com/RusTokRs/RusTok/actions/runs/51860562494)
passed the four exact SQLite/PostgreSQL cases on `acd9613`: all sixteen
observations reported one query and zero failures. The added concurrent
callback checks keep distinct one- and two-query observations and verify
three unobserved reads for another tenant do not enter either callback.
[Run 51862056496](https://github.com/RusTokRs/RusTok/actions/runs/51862056496)
passed all four exact backend/owner cases and all four attribution controls
on `04ac980`. Neither claims mounted or installed PostgreSQL performance
or global telemetry-disabled acceptance.

[Rendered WASI Component Evidence](../../.github/workflows/rendered-wasi-component.yml)
uses the real standalone owner renderer, one generated host contract test,
the pinned WASI P2 compilation target and the worker's actual root
interface validator. Until the SDK is published, the fixture explicitly
uses the checkout SDK via a Cargo command-line patch; it does not modify
the rendered manifest or substitute a published lockfile. It retains
bounded source, lockfile and component digests, not release admission.
[Run 51891598797](https://github.com/RusTokRs/RusTok/actions/runs/51891598797)
on `d1155b6` passed the renderer, generated host contract and actual
native WASI P2 compile, but failed the worker root-interface comparison
with `Mismatch`. The next run retains the actual bounded root import and
export names before admission. [Run 51893633393](https://github.com/RusTokRs/RusTok/actions/runs/51893633393)
confirmed fourteen extra WASI imports on the actual component. The SDK
and template now use a capability-only `no_std` WASI P2 guest runtime.
[Run 51895545777](https://github.com/RusTokRs/RusTok/actions/runs/51895545777)
on `8ed257d` passed three exact tests and the real component root
comparison: one broker import, one `run` export, zero ambient WASI imports.
The added local Wasmtime execution step uses the same component and rendered
scenario with exact output, repeated requests, a larger UTF-8 round trip
and grant/topic refusal checks. [Run 51897848496](https://github.com/RusTokRs/RusTok/actions/runs/51897848496)
on `4adee57` passed four focused invocations, including three successful
Wasmtime executions and both precise capability refusals. The workflow now
runs separate template and Alloy-reviewed fixture jobs with independent
source, component and runtime evidence. [Run 51899332056](https://github.com/RusTokRs/RusTok/actions/runs/51899332056)
on `56bb72c` passed all twelve exact invocations; both binaries had
one broker import, one `run` export and zero ambient WASI, three
successful executions and both exact refusals.
A separate targeted diagnostic binds the actual prepublication lock digest
to every fetched registry archive checksum and exercises the unchanged
worker cache policy. [Run 51902013907](https://github.com/RusTokRs/RusTok/actions/runs/51902013907)
on `58608be` passed both diagnostics: 38 checksummed archives,
12 independent build-script refusals and full cache-stage refusal in each
fixture. The WIT extraction diagnostic now runs independently pinned
actual `wasm-tools 1.263.0` on the same verified component, parses the
decoded root and records the unchanged comparator decision.
[Run 51903936673](https://github.com/RusTokRs/RusTok/actions/runs/51903936673)
failed both actual extractor calls. The released input decoder treats an
explicit dash as a filename; the worker now omits the positional input,
retaining exact stdin and nonzero-exit refusal. The checksum-verified
concrete-component decoder source also confirms the synthetic unversioned
`root:component/root` label; the worker now compares complete function
signatures and actual root names to the exact canonical owner WIT contract.
The fixture CI adds four identity/signature/root regression targets and
requires actual extracted-WIT acceptance.
[Run 51905888829](https://github.com/RusTokRs/RusTok/actions/runs/51905888829)
on `fe27bdf` extracted both unchanged components but the former comparator
returned `wit_contract_mismatch`. [Run 51907985233](https://github.com/RusTokRs/RusTok/actions/runs/51907985233)
on `f7d4a16` passed 28 exact invocations (12 template, 16 Alloy), scoped
formatting and real canonical WIT acceptance for both components. The four
identity/signature/root regressions and two subprocess regressions passed in
each job. Both extracted WITs have the same 290-byte SHA-256
`354f1cd66902875f2bfcd2af0ce38df9a8d621c2dc236da24ad9990b7e71f3a6`;
component, canonical WIT and executable digests are retained in the
[worker evidence](../../crates/workers/rustok-module-build-worker/docs/README.md).
Actual Wasmtime successes/refusals repeated; both complete cache stages again
refused the 12 build-script violations. Neither expected dependency refusal
nor local WIT acceptance is production build admission or deployment.

The new SDK source removes the guest codegen dependency closure by shipping
pinned maintainer-generated Rust, and replaces the allocator with
`talc 5.1.1`. The rendered CI regenerates those bytes with the exact pinned
`wit-bindgen-cli 0.63.0` executable and Rustfmt 1.100.1 before compiling the
unchanged fixtures. It must accept all four registry archives with the
unchanged worker policy, reconstruct and recheck the cold seed, verify
actual extracted WIT and prove linear-memory growth on a larger UTF-8
round trip. [Run 51942456814](https://github.com/RusTokRs/RusTok/actions/runs/51942456814)
on `298648d` passed 30 exact invocations (13 Template, 17 Alloy), scoped
formatting and byte-for-byte generator reproducibility. Each actual lock
had four checksummed registry archives (184,439 compressed bytes), zero
denials and verified immutable seed digest
`sha256:37c380589e20465239455b2bbb1b5685bb1c7e325d67eb0b3980a190da9c54e3`.
Both explicit build-script and native-link refusals passed with exact
archive checksums. Actual component sizes fell to 4,714 and 7,611 bytes;
identical extracted WIT and larger UTF-8 memory growth passed in real
Wasmtime. See [SDK evidence](../../crates/utils/rustok-module-sdk/docs/implementation-plan.md#script-free-guest-dependency-closure).
Previous refusal remains historical evidence. Publication and full isolated
worker admission remain separate.

The prepublication workflow now creates the actual SDK Cargo package and
checks the exact source inventory, canonical license, normalized standalone
manifest, clean revision and package lock before unpacking. It runs the exact
native package author API test, compiles both generated fixtures from the
same archive extraction using an external local patch, checks all extracted
files remain identical, and independently inspects the SDK archive through the
worker's existing strict parser. The four registry archives still undergo
the actual unchanged cache stage and verified seed. The candidate `.crate`
and source/lock/component evidence are retained as CI artifacts; they do not
create a registry release. [Run 51947404738](https://github.com/RusTokRs/RusTok/actions/runs/51947404738)
on `43d3e70` passed 34 exact invocations (15 Template, 19 Alloy) and scoped
formatting. Both independent packages contained the same 16 regular files,
18,815 compressed bytes and SHA-256
`d87a30804d92031dc305bed30713f26fd98d6355f4285c227305bbc0b97515cc`.
The native SDK author test, actual package archive parser and four-archive
cold seed passed in both jobs. The exact component hashes, WIT digests and
Wasmtime metrics matched the preceding checkout SDK run. The archive and
full source inventory are available in the [Template](https://github.com/RusTokRs/RusTok/actions/runs/51947404738/artifacts/17911414291)
and [Alloy](https://github.com/RusTokRs/RusTok/actions/runs/51947404738/artifacts/17911418196)
artifacts (7-day retention). See the [SDK package gate](../../crates/utils/rustok-module-sdk/docs/implementation-plan.md#exact-release-candidate-package).
Qualification is for the exact tested revision and archive; publication and
full worker admission remain separate.

The same workflow supports explicit manual registry-only verification:
select `sdk_registry_mode=true` with the qualified source revision and
archive SHA-256. It exclusively consumes the official index and registry
archive, validates the exact standalone source through the real module-init
owner command without regenerating its lock, and compiles both guests with
no Cargo patch. The unchanged worker stage must accept all five registry
archives and verify the seed. Prepublication CI exercises the exact registry
identity negative controls and owner CLI dry-run compilation.
[Run 51949970457](https://github.com/RusTokRs/RusTok/actions/runs/51949970457)
on `beb66bb` passed 35 exact Rust invocations, four exact Python controls,
both identical local packages, strict cache/seed, WIT and Wasmtime verification.
The positive registry path requires the SDK release and has not run. No
publication command is in the workflow. See the [SDK registry mode](../../crates/utils/rustok-module-sdk/docs/README.md#verify-an-already-published-sdk).

Dependency-specific checks on manifest/lockfile changes, release workflows,
and required repository approval evaluators retain their own triggers.

Preview an explicit Platform handoff with
`cargo xtask module test <slug> --profile platform --composition <core|content|digital-case> --dry-run`.
It reads the reviewed manifest and reports its byte digest and full owner
set, refusing omitted owners and any local platform execution. The preview
runs no commands; compare its digest to the separate selected CI run at the
reviewed revision. The independent plan CI
([run 51857757028](https://github.com/RusTokRs/RusTok/actions/runs/51857757028))
passed all three previews against the canonical installer plan, including
the exact required-owner drift and refusal controls on `e4b60fc`. It did
not run a full test suite or a selected platform release build.

For iterative backend changes, dispatch [Selected Composition CI](../../.github/workflows/selected-composition-ci.yml)
with `core`, `content`, or `digital-case` (Content is the default).
It resolves the existing reviewed build manifests using the native installer
planner, checks only the selected server and installer CLI graphs independently,
and runs the focused demo-intent contract with that CLI profile. For Content,
the same planner verifies the actual normal/build dependency boundary before
compilation, rejecting unselected owners (including Checkout and Digital Case)
rather than relying on feature names alone. It keeps a
separate Cargo cache per composition and never requests the full workspace or
all features. Core reuses the Core browser-smoke membership for Linux compile
feedback; this is not a Windows release build. The workflow is reusable and
also checks Content when its own definition changes on main. Full CI and
owner-specific evidence remain separate. Repeated main pushes supersede
older in-flight quick composition checks. The Content mounted storefront and
Pages cache-consumer workflows react to relevant owner changes rather than
unrelated workspace lockfile changes, and newer pushes supersede older push
runs. Use manual dispatch for exact evidence at a chosen revision; a cancelled
run is never a completed receipt.

The [Content Demo Native Pilot](../../.github/workflows/content-demo-native.yml)
is manual only. Its default dispatch runs the scoped settings and process
preflights; explicitly select `signed_install` for the long release build and
signed test plans with demo data off/on. That acceptance stage links the exact
Content server/CLI, provisions disposable controller/agent TLS identities and
PostgreSQL targets, and retains only bounded fixture evidence. It does not
declare production release admission.

### On-demand module control-plane evidence

[Module Control Plane Evidence](../../.github/workflows/module-control-plane-evidence.yml)
is an explicit scoped workflow, not the full CI aggregate or a new branch
protection requirement. Run it on main from Actions and choose `all`,
`owner`, `dynamic-build`, `static-distribution`, `operator-cli`, or
`journal-preflight`. Commits changing the
workflow itself trigger the owner suite by default. A workflow-changing commit
can explicitly select only worker evidence using `[evidence:dynamic-build]`
or `[evidence:static-distribution]` in its commit message. Include
`[evidence:operator-cli]` when the module diagnostic CLI adapter changed; without
worker tags the owner suite also runs. Include `[evidence:journal-preflight]`
when the offline server composition changes; it runs selected server
manifest tests, not a live PostgreSQL/Iggy handover. Other main pushes
never trigger or cancel it. Worker jobs can also be run manually.
Each job checks out the exact run SHA and uses Rust 1.100.1.

- Dynamic build worker regressions, the real pinned Cargo sparse-cache
  corpus and local launcher fixture, source/publication/dispatcher/transport
  library tests, strict worker Clippy and eight architecture guards. Exact
  authenticated-source tree and local drift regressions must execute. The separate
  preparation/final source partition and private terminal receipt recovery regressions must also execute. Shared
  library evidence and strict worker Clippy still run after a worker
  regression failure when architecture setup passed, without hiding the failure.
- Owner library tests including normally ignored PostgreSQL tests, serially
  against a disposable PostgreSQL 17 service with schema/role/database
  fixture privileges. The workflow requires specific fence, governance and
  node-lease, original build settlement claim/SQLite and PostgreSQL guard, and incomplete-projection dead-letter tests to actually execute.
  The SQLite and PostgreSQL fenced multi-page settlement regressions must
  execute, including exact budget limits and a later unresolved row.
  Strict owner Clippy includes integration-test targets and also runs after a
  failed test step, so runtime and lint blockers can be diagnosed in one run.
- Targeted operator CLI tests through the actual module command provider and
  SQLite owner schema, plus strict CLI Clippy. The page and exact request
  lookup must expose neither payloads nor execution authority; PostgreSQL RLS
  refusal and the bounded owner page are separately covered by owner tests.
- Static distribution worker library regressions and compilation of its
  worker, fixed launcher and publisher binaries.

Real Cargo runs against a job-private Cargo home; the parity test requires
all four named real-Cargo/launcher/corpus tests rather than accepting a
zero-test selection. No external registry publication credentials, production
database or deployment secrets are used. These jobs do **not** substitute
for hardened gVisor/Kata job-mount, provider-side quiescence, signed release
rollout, or live operator Recovery evidence.

### Owner evidence scheduling

Owner-specific compilation, PostgreSQL, multi-replica, Redis, Windows and
WASM evidence is costly and should not automatically compete with agents'
focused dispatches. The first owner workflow batch uses staggered weekly
slots (07:11–13:11 UTC across the seven days) and manual dispatch:

- 34 whole runtime suites: cache feature/memory, cache and worker/Redis
  hardening, event runtime/journal, field-definition and locale cache,
  marketplace cache/listing/seller, Groups moderation and Forum ACL
  runtime, registered Translation targets and policy/retention PostgreSQL,
  Translation composition, tenant background, scaffolding, Windows native
  deployment, and Leptos cart boundaries.
- 11 mixed suites: Forum locale/read-model/binding/backfill; Groups
  moderation adapter; Taxonomy Flex donor and PostgreSQL; Index contract,
  storage smoke and Product current-schema promotion; RBAC runtime.
  Their existing path-triggered source-contract jobs remain automatic.
  Compilation, database/runtime jobs and full evidence gates execute only on
  weekly schedule or manual dispatch. Skipped runtime/gate jobs on a source
  check do not constitute runtime success.

Every existing test, source verifier, toolchain, artifact and runtime gate
condition is retained; no automatic source-only job can publish a full
runtime-gate success. Manual runs at different revisions are isolated in
concurrency groups where the workflow has concurrency control. Dispatch
from a ref pointing to the revision under review and verify the checked-out
SHA and evidence metadata, for example:

```sh
gh workflow run groups-moderation-subject-postgres.yml --ref <branch-or-tag>
gh workflow run taxonomy-postgres-evidence.yml --ref <branch-or-tag>
```

A weekly snapshot is not exact evidence for an arbitrary earlier revision.
A change to a fingerprinted runtime input still requires a fresh successful
run for that revision. Existing historical run IDs and evidence receipts
are not rewritten. Workflows with strict push-only exact-main receipt
contracts (notably Pages artifact recovery), PR-diff-specific admission
checks, release/migration authority checks and the remaining owner-specific
suites are unchanged pending separate contract-aware review.

These are reproducible local commands with the pinned workspace toolchain:

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --no-deps -- -D warnings
cargo clippy --locked --workspace --all-targets --all-features --no-deps -- -D warnings
# Additional diagnostic review; not an additional blanket lint gate.
bash scripts/ci/clippy-review.sh
cargo check --locked --workspace --all-targets --all-features
cargo doc --locked --workspace --all-features --no-deps
cargo audit
cargo deny --locked --all-features check
rustup toolchain install nightly-2026-11-28 --profile minimal --no-self-update
cargo +nightly-2026-11-28 udeps --workspace --all-targets --all-features --locked
node --test scripts/verify/verify-workflow-action-pins.test.mjs
npm run verify:workflow-action-pins
actionlint -shellcheck='' -pyflakes=''
```

Use cargo-audit 0.22.2, cargo-deny 0.22.2, cargo-udeps 0.1.61,
actionlint 1.7.12, Typos 1.53.0, cargo-nextest 0.9.154 and cargo-llvm-cov
0.9.4 for matching CI tool versions. Rustfmt uses the workspace Rust 1.100.1
toolchain and standard formatting; it has no custom formatting config.
Nextest runs all workspace targets with all features, no fail-fast, and
PostgreSQL; rustdoc tests are separate. LLVM line coverage is checked against
the existing 75% minimum in `scripts/ci/coverage-threshold.env`.
The spell checker uses only the canonical `typos.toml` config.

### Clippy strict baseline and extended review

Clippy's default `all` set (correctness, suspicious, complexity, performance
and style) remains strict through `-D warnings`. The workspace adds nine deny
lints for debugging, incomplete implementation, output, float handling and
discarded must-use results. Locked workspace metadata confirms all 273 root
members inherit this policy at the configuration checkpoint. Strict CI
independently checks default and all features; neither profile proves the entire feature powerset or standalone
excluded/vendored packages. Existing owner-level minimal-feature and WASM
checks are not replaced.

The [extended review workflow](../../.github/workflows/clippy-review.yml) runs
daily at 06:37 UTC and on manual dispatch. The distinct
[review configuration](../../scripts/ci/clippy-review/clippy.toml) exercises
12 arguments, a 512-byte error, 5 enum names, type complexity 500 and a
1024-byte enum variant size (strict compatibility thresholds are 32, 4096,
16, 1000 and 4096 respectively). It also requests targeted diagnostics for
potentially lossy casts, fallible `From`, oversized futures, forgotten
destructors and undocumented unsafe blocks. It also enables six opt-in
Clippy diagnostics for shapes delegated by Doctor to the compiler ecosystem:
`map_err_ignore`, `format_push_string`, `mutex_atomic`, `mutex_integer`,
`or_fun_call` and `needless_collect`. These are review warnings, not
new blocking policy; deliberate error redaction, coordinated mutex state
and intentional allocations require owner judgment. The broad
`unused_results` and `let_underscore_must_use` checks remain explicit
opt-in captures rather than workspace-wide review noise. See the
[verified overlap register](../standards/logic-hygiene-patterns.md#verified-compiler-overlap).
These selected warnings are visible in the uploaded compiler log; unrelated compiler/strict lint failures
still fail the review run. There is no broad lint cap, auto-fix or
`continue-on-error`. The strict profile is not weakened. Promote diagnostics
to errors individually after triaging representative results; do not enable
all of pedantic, nursery or restriction. See the official
[Clippy lint groups](https://doc.rust-lang.org/clippy/lints.html).

 The pinned GitHub action
references remain checked even for subdirectory actions. The structural
actionlint gate does not yet imply complete shell/Python script lint
coverage. The scheduled [dependency workflow](../../.github/workflows/dependencies.yml)
runs RustSec, dependency-policy checks, the exception-expiry verifier and
outdated dependency reporting independently. Its scheduled/manual RustSec
matrix discovers every tracked `Cargo.lock` with a tracked colocated
`Cargo.toml` (including standalone workspaces). Each matrix job runs
cargo-audit 0.22.2 from that lockfile root without compiling or installing
the project, with fresh advisory/index data. Discovery failures fail the
workflow; one vulnerable root does not cancel other audits. The audit
logs source SHA, lockfile checksum, tool/version, database revision and
exit status. Unavailable yanked-crate checks fail rather than being
reported as complete. The existing root exception policy remains in
force, but a new standalone audit configuration requires extending the
exception verifier before admission. Cargo-deny, outdated and the full
CI aggregate's audit remain scoped to the central workspace; standalone
license/source policy is distinct from lockfile advisory coverage.
Do not suppress advisory reports without documented evidence in the existing
[exception register](../security/advisory-exceptions.md).

To run the same independent audit from a repository root or standalone
lockfile directory with the pinned tool installed:

```bash
repo=$(git rev-parse --show-toplevel)
bash "$repo/scripts/ci/audit-cargo-lockfile.sh"
```

The dependency workflow remains weekly and manually dispatchable, with no
new push or pull-request trigger. No automatic updates or builds are
performed for separately tracked dormant/optional targets.

The [npm Dependency Audit workflow](../../.github/workflows/npm-dependencies.yml)
discovers tracked package-lock.json roots, then audits each without
installation or package lifecycle scripts. It runs when manifests or
lockfiles change and on a weekly schedule. Locally, run in each lockfile
directory:

```bash
npm audit --package-lock-only --ignore-scripts --include=dev --audit-level=high
```

The audit reports all severity levels; high or critical findings make the
job fail. It does not run automatic dependency fixes. Results are distinct
from application compile/test or exploitability evidence.

The [CodeQL Advanced workflow](../../.github/workflows/codeql.yml) is the
independent SAST entry point. It analyzes Actions, Rust, JavaScript/TypeScript
and Python with `build-mode: none`, pinned actions, scheduled runs at 03:17
and 15:17 UTC, and manual dispatch. Managed Default Setup must remain disabled
to avoid blocking advanced SARIF uploads. Consult GitHub's
[advanced setup instructions](https://docs.github.com/en/code-security/how-tos/find-and-fix-code-vulnerabilities/configure-code-scanning/configuring-advanced-setup-for-code-scanning).
Check actual language jobs and scanned-file coverage in Code scanning Tool
status, not just a green workflow or the configured matrix. The
[quality verification plan](platform-quality-operations-verification-plan.md)
distinguishes configured coverage from executed evidence.

The following are not established by enabling a scanner: coverage of all
feature combinations, clean advisory results, proof of unsafe-code
correctness, or complete security coverage. Keep owner-specific test
evidence and prospective Miri/Kani or additional scanner work separate
from the shipped baseline, and select additional tools only for
demonstrated coverage gaps.

## Documentation & ADR Governance Verification

Platform documentation currency, links, metadata, and ADR governance are checked with:

```bash
npm run verify:docs
```

Constituent gates include:

- `npm run verify:adrs` — checks that every dated file in `DECISIONS/` is indexed exactly once, registry statuses use canonical vocabularies, supersession links resolve, and ADRs contain required governance sections.
- `npm run generate:docs-topology -- --check` — verifies that module topology tables in `docs/modules/overview.md` and Mermaid diagrams in `docs/architecture/diagram.md` stay synchronized with `modules.toml`.
- Internal link and anchor validation across platform entrypoints.
- Detection of unescaped literal escape characters (`\n`, `\t`) in documentation text.
- Prevention of forbidden stale terminology and ungrounded claims.
- Front matter schema validation on governed documentation.


For changes to managed native Install/Uninstall, run
`bash scripts/verify/verify-leptos-blog-package-selection.sh` and
`bash scripts/verify/verify-leptos-forum-package-selection.sh`. Also check the
native server and Leptos admin hydration against installation and removal
snapshots. The package checks do not replace signed staging rollout, data
retention, or rollback evidence.


For catalog-wide diagnosis, run
`python scripts/verify/verify-native-module-removal-matrix.py` with the
repository-pinned Cargo. It compares normal and build-time Cargo edges in the
native server and Leptos release profiles against temporary removal snapshots.
The TSV distinguishes protected modules, rejected release selections,
fully or partially sliced runtime/UI packages, and missing baseline evidence.
Historical owner crates with only the `migrations` feature are listed
separately; additional features and shared UI packages are not ignored.
Every row also checks the dependent modules and connectors omitted from its
fixture. This does not execute or authorize a cascading uninstall.
Repeat `--module` for a focused check (for example, `--module media --module profiles`).
Use `--strict` to require full runtime/UI package slicing for the selected cases.
This is package-graph evidence, not a lifecycle, browser, or rollout test.

## Minimum Verification Path for Platform Modules

For scoped platform modules, the canonical local path is:

```powershell
cargo xtask module validate <slug>
cargo xtask module test <slug>
```

`module validate` checks the module contract and local docs, while `module test` builds a targeted test/check plan for the module itself and its UI packages.

If the composition contract of the entire platform changes, additionally run:

```powershell
cargo xtask validate-manifest
```

## Reference Artifacts Pipeline (DOC-09 / B11)

For phase 1 of DOC-09, use a single cross-platform Node.js exporter of reference artifacts:

```bash
node scripts/verify/export-reference-artifacts.mjs artifacts/reference
```

In CI and Unix environments, `scripts/verify/export-reference-artifacts.sh` remains a thin
wrapper over the same exporter; there is no separate Bash implementation.

What the script does:

- generates rustdoc for `rustok-server` and `rustok-workflow` (unless `SKIP_RUSTDOC=1` is set);
- saves OpenAPI to `openapi/openapi.json` and `openapi/openapi.yaml`;
- saves full GraphQL introspection to `graphql/introspection.json`;
- saves GraphQL SDL from `/api/graphql/schema.graphql` to `graphql/schema.graphql`;
- writes `manifest.json` and legacy `manifest.txt` with timestamp/base_url/git commit.

Environment variables:

- `RUSTOK_BASE_URL` — base URL of the server (default `http://127.0.0.1:5150`);
- `SKIP_RUSTDOC=1` — skip `cargo doc` and export only API artifacts.

Minimum verification set for PR (B11):

```bash
cargo xtask --help
node scripts/verify/export-reference-artifacts.mjs artifacts/reference
node scripts/verify/verify-reference-artifacts.mjs artifacts/reference
rg -n "openapi/|graphql/|manifest.json" artifacts/reference -S
```

## Reference Artifacts Pipeline in CI (DOC-09 / B12)

Phase 2 for DOC-09 is executed via the CI job `reference-artifacts` in
`.github/workflows/ci.yml`.

The job must:

- start the runtime (`rustok-server`) and wait for `/api/openapi.json`;
- run `scripts/verify/export-reference-artifacts.sh artifacts/reference`;
- verify the layout and export completeness via `node scripts/verify/verify-reference-artifacts.mjs artifacts/reference`;
- publish `artifacts/reference/**` via `actions/upload-artifact`;
- be included in the aggregate gate `ci-success`.

Minimum check for B12 in PR:

```bash
rg -n "reference-artifacts|export-reference-artifacts|upload-artifact|ci-success" .github/workflows/ci.yml
```

## Windows Hybrid Path

On the current Windows environment, the mandatory local verification path must not depend on Bash as a hard prerequisite.

Minimum Windows-native set:

```powershell
cargo xtask module validate <slug>
cargo xtask module test <slug>
npm run verify:i18n:ui
npm run verify:i18n:contract
npm.cmd run verify:storefront:routes
powershell -ExecutionPolicy Bypass -File scripts/verify/verify-architecture.ps1
```

Additionally:

- Python-dependent checks are run via the installed Python.
- Bash-only scripts are allowed as legacy/perimeter checks, but not as the sole way to confirm a module contract on this machine.
- Fast source-level runtime invariant checks that do not require full Rust compilation may live in `scripts/verify/*.mjs`; current example is `node scripts/verify/verify-runtime-context-invariants.mjs` for channel context/cache-key, locale-cache metrics and evidence `pages -> page_builder`.
- The CI job `migration-smoke` sets `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to its isolated PostgreSQL service and runs `./scripts/verify/verify-migration-smoke.sh` in apply-from-zero and incremental modes. Set the same variable to an isolated instance before local runs.

## Runtime/Backend Regression Runbook

Quick diagnostics for persistent backend/runtime guardrails:

| Symptom                                            | Quick Check                                                                                                                                                                                                                                             | What to Look at on Failure                                                                                                                                                                                                                 |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Drift module graph / `pages` dependencies          | `cargo xtask validate-manifest` + `node scripts/verify/verify-runtime-context-invariants.mjs`                                                                                                                                                           | `modules.toml`, `docs/modules/registry.md`, runtime `dependencies()` evidence and registry contract tests must all consistently hold `pages -> [content, page_builder]`.                                                                   |
| Channel resolution without locale/OAuth dimensions | `node scripts/verify/verify-runtime-context-invariants.mjs` + targeted `cargo test -p rustok-server middleware::channel`                                                                                                                                | Source-order middleware chain must execute as `locale -> auth_context -> channel`; `RequestFacts` must take `ResolvedRequestLocale.effective_locale` and `AuthContextExtension.client_id`, and `ChannelCacheKey` must include both fields. |
| Locale DB amplification / cache regression         | `cargo test -p rustok-server middleware::locale` and check `/metrics` for `rustok_tenant_locale_cache_hits_total`, `rustok_tenant_locale_cache_misses_total`, `rustok_tenant_locale_db_queries_total`, `rustok_tenant_locale_cache_invalidations_total` | Repeated tenant-bound requests within TTL should produce cache hits, disabled locale should remain limited by tenant policy, invalidation/TTL should update the snapshot.                                                                  |
| Migration dependency failure                       | `./scripts/verify/verify-migration-smoke.sh` and `RUSTOK_MIGRATION_SMOKE_INCREMENTAL=1 ./scripts/verify/verify-migration-smoke.sh`                                                                                                                      | Check `migration_dependencies()` in module crates, aggregation in server migrator, duplicate/cycle/missing dependency tests and FK/cross-module migration order.                                                                           |

For local short iterations, start with fast source-level checks (`node ...` / `rg`), and leave PostgreSQL smoke for migration changes or CI when the build starts taking too long.

## Roles of `xtask` and `scripts/*` (Updated 2026-05)

To avoid duplicating tooling and diverging contracts:

- `xtask` (Rust) — **canonical entrypoint** for platform and module contracts that must run identically on Linux/macOS/Windows.
- `scripts/verify/*.sh` and `scripts/verify/*.mjs` — **perimeter and specialized audit checks** where fast grep/smoke and shell orchestration are more important.
- `scripts/verify/*.ps1` — parity scripts for Windows where a Bash check is mandatory but must have a native fallback.

Practical criteria for choosing an implementation:

1. **Write in `xtask` (Rust)** if:
   - the check is part of the mandatory module acceptance path;
   - cross-platform support without Bash is required;
   - structured parsing is needed (`modules.toml`, manifests, wiring, registry contracts).
2. **Keep in `sh`/`mjs`** if:
   - it is a perimeter/security smoke with many external CLIs;
   - the check is ad-hoc audit in nature and not a module gate;
   - speed of edits in CI orchestration is critical.
3. **Remove/collapse duplicates** if:
   - one script only proxies another without added logic;
   - the command is already covered by `cargo xtask ...` and does not add a separate contract.

## GitHub Actions Failure Logs

Pull the most recent completed failed GitHub Actions run directly to the local
workspace with:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/ci/download-failed-logs.ps1
```

The command uses the GitHub Actions logs API, replaces `errors/`, and writes
the flattened job logs plus `metadata.json` into that one local directory.
It creates no auxiliary workflow runs or artifacts. The directory is ignored
by Git. The existing `nextest-logs` artifact remains available directly from
the main CI workflow for the focused Rust test output.

## Page Builder FBA Verification Baseline (Wave 0/Wave 1 Gate)

For the `page_builder -> pages` track, the mandatory minimum gate before advancing between waves:

```bash
node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-fba-baseline.mjs
```

Baseline gate composition:

1. parity of provider/consumer contract versions;
2. required fallback/toggle profile structure;
3. toggle profile value consistency (`all_on/publish_off/preview_off/builder_off`).

This baseline gate is a mandatory artifact for Sprint/Wave evidence; the remaining Page Builder work is tracked in `docs/modules/page-builder-backlog.md`.

## What Is Considered Mandatory for Module Unification

When changing the module system or a module's local contract, verify not only the code but also the documentation layer:

- presence of `README.md`, `docs/README.md`, `docs/implementation-plan.md`;
- consistency of `modules.toml` and `rustok-module.toml`;
- correctness of admin/storefront manifest wiring;
- accuracy of central docs in `docs/modules/*` and `docs/index.md`.

Support/capability crates may participate in general documentation unification, but scoped `module validate` applies only to slugs from `modules.toml`.

## How to Use the Plan Set

1. Start with the [summary verification plan](./PLATFORM_VERIFICATION_PLAN.md) if a broad run is needed. Its current-cycle cursor is the source of truth for resume order: Core modules first, then `apps/server`, non-module foundation crates, optional/domain modules, public surfaces, and closing gates.
2. Switch to the profile plan if a specific circuit is changing: foundation, API, frontend, RBAC, UI libraries.
3. For targeted module work, first run `cargo xtask module validate <slug>`, not a full workspace-wide run.
4. Record unresolved blockers in the profile plan or in the local docs of the corresponding component, rather than turning `docs/verification/README.md` into a backlog.

## Cyclic Pre-Release Runs

The summary plan is also the durable controller for repeated agent sweeps. During a
cycle, each visited component records the current cycle identifier, status, findings,
fixes, evidence, next action, and resume command under
`## Periodic release verification handoff` in its existing
`docs/implementation-plan.md`.

Only the summary plan owns resettable queue marks and the active cursor. The local
handoff owns component-specific resume evidence. A local completion from an older
cycle never completes the component in a new cycle. After the closing gate, the agent
increments the cycle identifier, resets the summary queue, and starts again from the
Core modules. `rustok-core` remains a separate foundation crate and must not be
described as a Core module.

### Principle for Operational Script Tests

- Tests in `scripts/tests/*` and `scripts/ci/test_*.py` must use isolated fixture directories (`mktemp` / `tempfile`) and not depend on the current state of the repository.
- The repository may temporarily contain drift/legacy data; this must not make script tests flaky during local runs and in CI.

## Update Policy

When architecture, API, UI contracts, module system, observability, or quality gates change:

1. Update local docs of the affected `apps/*` or `crates/modules/*`.
2. Update the profile verification plan in this folder if the verification procedure itself changed.
3. Update related central docs in `docs/modules/*`, `docs/architecture/*` and `docs/index.md`.
4. If a module's acceptance contract changes, synchronously update the [manifest-layer contract](../modules/manifest.md).

## Statuses

- `Not started`
- `In progress`
- `Completed`
- `Blocked`

> Document status: current. For the module system, this README must remain synchronized with `cargo xtask module validate`, `cargo xtask module test` and central docs in `docs/modules/*`.

## Return-restock identity source contract

The [Commerce handoff](../../crates/modules/rustok-commerce/docs/implementation-plan.md#return-restock-identity-source-evidence)
and [accepted native amendment](../../DECISIONS/2026-10-21-shipment-stock-port-and-return-restock.md#return-restock-identity-amendment-2026-10-31)
separate source evidence from unrun Rust, SQL/locking, mounted and remote behavior.

Read-only checks (no tests/provider/SQL execution):

```bash
npm run verify:commerce:return-restock-identity
node scripts/verify/verify-order-read-port.mjs
node scripts/verify/verify-order-read-port-diagnostic-safety.mjs
node scripts/verify/verify-commerce-storefront-post-order-read-cutover.mjs
```

Maintainer-only, unrun here: `npm run test:verify:commerce:return-restock-identity`,
`cargo test -p rustok-order --lib inventory_binding_tests`,
`cargo test -p rustok-inventory --lib return_restock::tests`,
`cargo test -p rustok-commerce --lib return_restock::tests` and
`cargo test -p rustok-commerce --test order_inventory_reservation_test`.
The read-only guard and companion maintainer command are included in the existing ecommerce
source/test command groups respectively, without changing CI workflows. Source evidence does
not certify the separate shipment/cancel/reopen, historical movement or outbox/Index tail.
The guard also preserves the existing inactive-location storage rule: sorted receiving-location
locks and an actionable archived-write refusal precede levels/receipts, while archived exact
replay remains read-only. The added native regression installs the actual storage guard in its
fixture definition; tests and concurrent PostgreSQL/SQLite archival evidence remain unrun.

## Shipment-stock provenance source contract

The [Commerce handoff](../../crates/modules/rustok-commerce/docs/implementation-plan.md#shipment-stock-provenance-source-evidence),
[owning amendment](../../DECISIONS/2026-10-21-shipment-stock-port-and-return-restock.md#shipment-identity-and-native-movement-provenance-amendment-2026-11-01)
and [source record](../../crates/modules/rustok-commerce/contracts/evidence/shipment-stock-provenance-source.json)
separate the implemented native shipment/cancel/reopen boundary from unrun behavior.

Read-only source checks (not tests, SQL/carrier calls or runtime certification):

```bash
npm run verify:commerce:shipment-stock-provenance
node scripts/verify/verify-commerce-graphql-fulfillment-command-owner-port-cutover.mjs
node scripts/verify/verify-commerce-return-restock-identity.mjs
```

58 focused Rust regression definitions are declared, all uncompiled/unrun: Commerce physical 16,
F owner 22, selected recovery 2, selected pagination 5, I scope/budget 7, internal F current-schema/
outcome 4 and HTTP context 2. The evidence explicitly selects the four relevant internal cases.
The companion declares 30 Node source-mutation cases, also unrun and maintainer-only. Commands to run separately, not executed by the agent:

```bash
cargo check -p rustok-inventory
cargo check -p rustok-fulfillment
cargo check -p rustok-commerce
cargo test -p rustok-commerce --test order_inventory_reservation_test shipment_stock_provenance
cargo test -p rustok-fulfillment --test shipment_stock_owner_test
cargo test -p rustok-fulfillment --test provider_operation_journal_test
cargo test -p rustok-fulfillment --lib services::provider_operation_recovery::tests
cargo test -p rustok-commerce --lib services::order_cancellation::selected_fulfillment_tests
cargo test -p rustok-commerce --lib services::fulfillment_reconciliation::tests
cargo test -p rustok-inventory --lib shipment_stock::scope::tests
cargo test -p rustok-commerce --lib controllers::admin::fulfillments::shipment_context_tests
cargo test -p rustok-commerce --test graphql_runtime_parity_test
npm run test:verify:commerce:shipment-stock-provenance
```

Also run affected existing fulfillment service/progress/provider-journal suites. Real migration
installation/down refusal, PostgreSQL/SQLite transaction upgrades and contention, rollback/global
collisions, known/unknown carrier outcomes, mounted human/OAuth context and selected/remote
adapters require behavioral evidence. Neither source markers, syntax parsing, WASM formatting
nor a deadline phase check supplies that evidence or SQL statement timeout guarantees.

No previous adoption one-shot script is a verification command. Do not rerun it. Both new
migrations are unexecuted: I `m20261101_000025_create_shipment_stock_proofs` and F
`m20261101_000121_enforce_provider_effect_admission` after F120. Drain old stock/provider
writers before coordinated installation/enablement. Verify explicit same-key no-effect requeue,
retained-reference CAS, shared malformed-state fences and private release under current schema.
No historical backfill, applied payload rewrite or existing return-item PK rewrite is introduced.
Unpaid-return eligibility, partial-inspection top-ups and full stock event/outbox/Index/Order/
deployment convergence remain open; Product step 8 is not complete.

### Inventory anonymous quantity prerequisite (source only)

- Read-only source guard: `node scripts/verify/verify-inventory-quantity-release.mjs`.
- Maintainer regressions (uncompiled/unrun by the agent):
  `cargo test --locked -p rustok-inventory --lib services::inventory::reservation_release::tests`,
  `cargo test --locked -p rustok-commerce --test inventory_service_test quantity_release`, and
  `node scripts/verify/verify-inventory-quantity-release.test.mjs`.
- [Owner API](../../crates/modules/rustok-inventory/CRATE_API.md#anonymous-quantity-reservations-2026-11-01-source-only)
  and [source record](../../crates/modules/rustok-inventory/contracts/evidence/quantity-release-source.json):
  27 Rust/10 Node definitions only; no test, SQL, compilation, native/UI, locking, relay or
  notification delivery proof. Both suppression fixtures are explicitly SQLite-only.
- Quantity commands remain non-idempotent. Canonical reservation typed invalidations,
  current actor/context, Rust-generated schema digests and real transport/consumer wiring remain
  pending; a source guard cannot certify Search/generic Index convergence or Product step 8.

## Inventory reservation facts and acknowledged delivery

The [owner contract](../../crates/modules/rustok-inventory/CRATE_API.md#reservation-invalidation-facts-2026-11-01-source-only)
and [source packet](../../crates/modules/rustok-inventory/contracts/evidence/reservation-events-source.json)
separate source wiring from actual SQL, relay/Iggy, receive/cursor ACK, restart and Search proof.
Read-only checks (not tests):

```bash
node scripts/verify/verify-inventory-reservation-events.mjs
node scripts/verify/verify-inventory-quantity-release.mjs
node scripts/verify/verify-inventory-stock-events.mjs
node scripts/verify/verify-inventory-reservation-owner-context.mjs
node scripts/verify/verify-inventory-reservation-local-context.mjs
node scripts/verify/verify-inventory-admin-native-error-safety.mjs
node scripts/verify/verify-ecommerce-fba-registries.mjs
node scripts/verify/verify-ecommerce-fba-contract-evidence.mjs
```

Maintainer-only regression commands, **not executed by this continuation**:

```bash
cargo test --locked -p rustok-events --lib inventory_reservation
cargo test --locked -p rustok-core --lib events::contract_delivery::tests
cargo test --locked -p rustok-commerce --test inventory_service_test reservation_events
cargo test --locked -p rustok-search --lib reservation_contract_tests
cargo test --locked -p rustok-modules --lib event_delivery::contract_projection_tests
cargo test --locked -p rustok-server --lib services::event_transport_factory::contract_delivery_tests
node scripts/verify/verify-inventory-reservation-events.test.mjs
```

Canonical generation is separate from tests and must use only:

```bash
cargo run --locked -p rustok-events --example event_contract_digests -- --write
```

The generated artifact is unchanged here (Cargo/rustc absent); existing pending Checkout-family
admission remains. All 34 Rust/10 Node definitions are uncompiled/unrun. Transport doubles and
SQLite fault sources do not prove PostgreSQL/MySQL locks, actual Iggy or cursor/ACK behavior.
Product-scope Search serialization needs real concurrency/reordered/rebuild/delete evidence;
generic Index's Inventory-owned source/revision/consumer and Product step 8 remain incomplete.

## Inventory catalog deletion prerequisite

The [Inventory owner plan](../../crates/modules/rustok-inventory/docs/implementation-plan.md#catalog-deletion-safety-2026-11-01-source-only),
[Product collaboration contract](../../crates/modules/rustok-product/docs/product-lifecycle-collaboration.md#catalog-deletion-retention-2026-11-01-source-only)
and [source packet](../../crates/modules/rustok-inventory/contracts/evidence/catalog-deletion-source.json)
separate source checks from compilation, backend behavior, migration rollout and runtime proof.
Read-only source entrypoints (do not import/run regression companions):

```bash
node scripts/verify/verify-inventory-catalog-deletion.mjs
node scripts/verify/verify-product-lifecycle-collaboration.mjs
node scripts/verify/verify-product-catalog-schema.mjs
node scripts/verify/verify-commerce-admin-product-route-error-context.mjs
node scripts/verify/verify-ecommerce-public-port-error-safety-v2.mjs
node scripts/verify/verify-ecommerce-fba-registries.mjs
node scripts/verify/verify-ecommerce-fba-contract-evidence.mjs
```

Maintainer-only regression commands, **not executed by this continuation**:

```bash
cargo test --locked -p rustok-inventory --lib services::bootstrap
cargo test --locked -p rustok-product --lib inventory_deletion
cargo test --locked -p rustok-commerce --lib deletion
cargo test --locked -p rustok-commerce --test catalog_service_test inventory_catalog_deletion
cargo test --locked -p rustok-commerce --test product_event_index_integration_test
node --test scripts/verify/verify-inventory-catalog-deletion.test.mjs
```

There are 31 new Rust/10 Node definitions, all uncompiled/unrun. Real PostgreSQL READ COMMITTED
contention/isolation refusal, MySQL current reads, SQLite conflicts/rollback, receipt replay,
actual HTTP/GraphQL/mounted clients and I026 up/down/query-plan evidence remain gates. Normal
I026 index creation may block writers; use a controlled rollout window and retained backups.
Existing migrations/receipt identities are unchanged. Native deletion is not arbitrary-SQL or
historic-downgrade safety, history purge, stock disposal or a general retirement workflow.
Leptos remaining Product CRUD still uses generic GraphQL gateway/redaction and non-durable
retained keys, not general native CRUD; full actionable presentation/recovery parity remains
incomplete. No destructive SKU UI is enabled. Inventory Index revisions/baseline/tombstones/
all-writer publication/source/selected bridge/worker and Product step 8 are still open.

## Inventory quantity writer prerequisite (2026-11-01; source only)

The [owner plan](../../crates/modules/rustok-inventory/docs/implementation-plan.md#quantity-writer-prerequisite-2026-11-01-source-only)
and [source packet](../../crates/modules/rustok-inventory/contracts/evidence/quantity-writes-source.json)
cover the real native set/adjust and Product bootstrap quantity writer, not a generic Index source.

Direct read-only source check (does not import test callbacks):

```sh
node scripts/verify/verify-inventory-quantity-writes.mjs
```

Maintainer-only commands below are recorded, **not executed by the agent**:

```sh
cargo check -p rustok-inventory -p rustok-product -p rustok-commerce --all-targets
cargo test -p rustok-inventory services::quantity::tests
cargo test -p rustok-product quantity_errors
cargo test -p rustok-commerce --test catalog_service_test inventory_quantity_writes
cargo test -p rustok-commerce --test inventory_service_test
cargo test -p rustok-commerce --lib quantity_errors
node --test scripts/verify/verify-inventory-quantity-writes.test.mjs
node --test scripts/verify/verify-inventory-admin-boundary.test.mjs
```

33 Rust/10 Node new quantity definitions plus the existing migrated regressions remain unrun.
All SQL, isolation/locking/phantom/ignored-effect/rollback and receipt cases are source definitions,
not backend evidence. No historical migration or event digest changes. Native quantity writes are
not idempotent, existing Inventory generic client redaction remains, and no client recovery/parity
or readiness status is promoted. Explicit installation baseline/revisions/tombstones/all-writer
publication/selected Distribution bridge/Index readiness and Product step 8 remain incomplete.

This slice changes internal Rust errors and finite existing error envelopes, not a GraphQL field,
HTTP route, external DTO shape or event schema; reference schema artifacts are not regenerated.
The canonical root-event digest is byte-preserved. This is not canonical digest generation or
runtime envelope/transport certification.

Executed source checks: 19/23 direct guards passed; the four nonzero results are byte-identical
to the reconstructed dirty task-entry baseline (`inventory-availability-quantity-context` 2,
`inventory-port-diagnostic-safety` 2, `ecommerce-public-port-error-safety-v2` 9,
`product-catalog-receipts` 1). Rust syntax/format (32 files), Node syntax (four, no companion
imports), JSON parse (four), Prettier (eight) and scoped links/whitespace passed. The remediation
gate passed diff invariants but architecture metadata and clippy remain Cargo-blocked. See the
packet for exact command/output identities; none of these checks executes the 33/10 regressions.

## Inventory source-history owner continuation (2026-11-01; source only)

Read-only: `node scripts/verify/verify-inventory-source-history.mjs` or
`npm run verify:inventory:source-history`. The separate companion command
`npm run test:verify:inventory:source-history` executes eight Node checks.
Both checks also run at the start of the combined Index M8 runner (except `--price`).
The [source packet](../../crates/modules/rustok-inventory/contracts/evidence/source-history-source.json)
records 18 new Rust definitions (six owner pure, one isolated physical-plan storage definition and eleven Commerce persistence/caller definitions),
uncompiled/unrun at that historical checkpoint. Maintainer commands: `cargo test -p rustok-inventory source_history::`,
`cargo test -p rustok-commerce --test catalog_service_test inventory_source_history::`.

I027 creates four empty owner tables and refuses downgrade while any has retained state. It
initializes no installation and touches no historical migration payload. Apply it before matching
binaries because actual writes now check owner tracking metadata even before explicit opt-in.
Controlled PostgreSQL READ COMMITTED/SQLite rollout, backups, advisory/snapshot contention,
page interruption/replay, ignored exact effects, commit uncertainty, cleanup and downgrade evidence
remain maintainer-run. Native baseline commands enforce the current context budget using the
existing core timeout helper; rollback is awaited, and commit timeout is an unknown outcome.
Baseline identities are creator-actor bound; automatic reassignment/reset/abort is not provided.

The quantity packet's old migration-registry hash remains historical evidence, not a ban on
adding governed migrations to executable `mod.rs`. Its immutable payload/shared-helper/event
checks remain pinned; the source-history guard checks I027, the real fixture registry, and
the tenant proof delegated to Product for both the Variant and its parent. The original
Event digest hash verifies the [byte-for-byte task-entry copy](../../crates/modules/rustok-inventory/contracts/evidence/source-history-event-digests.json)
from `16cb22206ca19de8218f47a1056d946105c7b09f`, not the evolving Events registry. The
source packet and its original hash are unchanged.
No wire/GraphQL/HTTP schema changed, so no such generated artifacts were edited; the unchanged
canonical event digest is not a generation/runtime certification. Native actionable error/client
parity, canonical versioned publication/relay and selected generic Index integration remain open.

## Inventory canonical source delivery (2026-11-02; source only)

`node scripts/verify/verify-inventory-source-delivery.mjs` is read-only source evidence, not a test
or Rust/SQL/runtime proof. The separate `.test.mjs` companion has ten opt-in maintainer-run
definitions, not executed here. [Evidence](../../crates/modules/rustok-inventory/contracts/evidence/source-delivery-source.json)
lists 26 new Rust definitions for sealed schema, real owner callers, canonical storage/relay and
host memory/fan-out; existing physical/source-error definitions are strengthened too.

Current actor and retained UUID/version share the owner transaction. Fresh final activation
shares receipt/checkpoint/active transition; staged seeds emit no ready facts. Required Inventory
handling refuses unmatched broker-only success; Product remote-only routing stays supported.
Transport doubles do not prove Iggy cursor behavior. No tests, compilation, SQL, migrations or
runtime run. Architecture guard cannot obtain Cargo metadata: cargo is absent. Formatting,
syntax, arity and markers do not prove typing/digest generation/backend/concurrency/durable replay/
current-authority Distribution/Index/persist-before-ACK. Historical migration/root/reservation
payloads and digest are pinned. Earlier active baselines need explicit operator reconciliation,
not synthetic status/journal facts. No live baseline before real handlers plus operator recovery;
no Index or Product step-8 promotion.

## Selected Inventory Index consumer and targeted review (2026-11-02; source only)

The [selected Distribution contract](../../crates/modules/rustok-distribution/docs/inventory-index.md)
and [source/review packet](../../crates/modules/rustok-inventory/contracts/evidence/source-index-consumer-source.json)
cover native Inventory history, Auth-owned current service contexts, canonical Secrets fresh
resolution, generic durable refresh and original-identity replay. The targeted review fixes
a stale-cache-fill race, orphan-checkpoint/unproven completion, PostgreSQL inbox schema decoding
and stale regression table/column names. Actor mapping is checked against and delegates to
canonical `AuthContext::port_actor()`; its intentional service `client_id` identity is retained. It does not implement
backoff or original failed/cancelled-job operator recovery.

Direct read-only source checks, not tests or typing/backend proof:

```sh
node scripts/verify/verify-inventory-index-consumer.mjs
node scripts/verify/verify-index-source-refresh-event.mjs
node scripts/verify/verify-index-mutation-storage.mjs
node scripts/verify/verify-index-replay-job-leases.mjs
node scripts/verify/verify-index-replay-multipage-runner.mjs
node scripts/verify/verify-index-replay-runtime-composition.mjs
```

Maintainer-only commands below are recorded, **not executed by the agent**:

```sh
cargo check -p rustok-secrets -p rustok-auth -p rustok-index -p rustok-distribution -p rustok-server --all-targets
cargo test -p rustok-secrets --lib
cargo test -p rustok-server worker_service_context::tests
cargo test -p rustok-distribution inventory_index::tests
cargo test -p rustok-index source_replay_job_tests
cargo test -p rustok-index source_replay_scheduler
cargo test -p rustok-index source_refresh_event_tests
node --test scripts/verify/verify-inventory-index-consumer.test.mjs
```

Two ignored PostgreSQL definitions require an explicitly isolated database supplied through
`RUSTOK_INVENTORY_INDEX_DATABASE_URL`, with schema-creation permission. They cover empty baseline
activation and changed/duplicate/tombstone delivery through the selected bridge and actual Index
storage, but use a test-only authority port: they do not certify real OAuth or deployment grants.
With that database deliberately configured, the maintainer can run:

```sh
cargo test -p rustok-distribution inventory_index::tests::postgres_ -- --ignored
```

Executed read-only review checks: Rust syntax/Scalar format for nine files, Node syntax for two,
JSON parsing, Prettier for thirteen files, scoped whitespace/diff and new local link targets.
Twenty-eight of thirty-eight source guards pass; the other ten match the immutable review entry
(nine byte-identical, one requiring only snapshot-root normalization in a Product Node stack).
The remediation gate passes diff invariants but cannot obtain Cargo metadata because `cargo`
is absent; clippy is not reached. These results do not establish typing or behavior.

The review adds seven Rust/five Node definitions without execution. Secrets regression sources
retain tenant policy, other consumers' cache behavior and an overlapping older cache fill.
Index definitions retain original identities/cursors and refuse both missing and incomplete
completion proofs. Compilation, real credentials/rotation/revocation, PostgreSQL locking,
concurrency, restart, broker ACK, canonical digest admission and full operator-client recovery
remain gates. No live source/Index/Product step-8 readiness is inferred from parsing or markers.
