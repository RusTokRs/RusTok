# Documentation `rustok-installer`

`rustok-installer` is a support crate for the RusToK hybrid installer. It is not
a platform module and does not participate in tenant-level enable/disable.

## Purpose

The crate defines the common installer contract reused by:

- CLI `rustok-cli install ...`;
- HTTP surface `/api/install/*`;
- first-run web wizard;
- dev wrappers such as `cargo xtask install-dev`.

## Boundaries

- PostgreSQL is the default production DB and the only production-ready engine.
- SQLite is allowed only for `local`, `demo` and `test` scenarios.
- Module selection controls tenant enablement and build/profile intent, but not
  physical exclusion of module-owned schema from the global `Migrator`.
- `SeedProfile` selects sample-content intent, not module activation. The reviewed install plan supplies explicit module selection independently.
- After deployment, the shared executor checks the verifier's effective
  module set against the applied seed selection. Every module selected for
  enablement must be available and every module selected for disablement
  must remain unavailable. Unselected modules can remain enabled by the
  composition or the tenant. A mismatch records `RecoveryRequired` without
  writing a successful verification or finalization receipt. This check
  observes the adapter's policy snapshot and does not change module state.
- `SeedExecutionRequest` composes tenant, identity, role and module owner ports;
  it has no server model or database adapter dependency and is exposed by the
  default `seed-runtime` feature.
- Seed content requests require the development profile, a non-empty path,
  a content loader and an admin request; known missing prerequisites fail before
  any owner port is called. Loader failures and partial outcomes stop the seed
  unless continuation is explicitly enabled. Continued failures remain visible
  in the content outcome, including failures with an unknown affected-item count.
  A loader outcome must identify the requested module.
- Install-plan, state, receipt, preflight, deployment, secret, and executor
  contracts remain available without default features so the web wizard can
  share their exact types without linking the native seed runtime.
- Rollback after schema application must not promise a universal reverse
  migration; production restore relies on backup/snapshot.
- The default local/monolith installation lives under one operator-selected
  instance root on any supported operating system. Configuration, operations
  tools, releases, sources, object storage, bundled-service data, state, work,
  caches, logs, and runtime files use canonical relative subdirectories. A fixed Linux path,
  root privilege, container, or global package-manager layout is not required.
- Physical paths are trusted host placement facts, never distribution/module/
  migration/object identity. Advanced adapters may map logical subtrees to
  external storage, OCI layers, volumes, logging, or runtime facilities.

## Portable instance root

The local CLI selects the directory explicitly; it is not a compiled-in or
Linux-specific default. Relative input is allowed and resolves from the CLI
invocation directory:

```text
rustok-cli install plan --root .
rustok-cli install plan --root D:\Sites\shop-a
rustok-cli install plan --root /home/operator/shop-a
```

The resulting plan derives the same relative layout in every case. An
independent installation selects another root and separate database/object
authority. The web wizard uses only a root chosen or allowlisted by its trusted
local host adapter. The shared installer executor and current CLI/HTTP adapters
already use this placement contract; storage, release materialization, build
work, caches, logs, and runtime files derive from the selected root.

Multiple instances do not need separate binaries or a machine-global install
directory. Each process receives its own `RUSTOK_INSTANCE_ROOT`, database
credentials, object-store namespace, listen address, and process supervisor
unit. The same immutable release may be materialized independently in those
roots without changing its release ID or digests.

Apply accepts an absent/empty root or the exact marker for resuming the same
installation. It never recursively deletes the selected directory or unrelated
files; failed-attempt cleanup removes only create-only entries proven to belong
to that attempt.

Runtime processes inspect this layout without claiming it. When
`state/instance.json` exists they reuse its durable `instance_id`; when it does
not exist, path inspection remains non-authoritative and does not write a
marker. Only installer bind/prepare may turn an empty root into an owned
instance.

The physical tree is deliberately small and predictable:

```text
<instance-root>/
|-- config/                         instance configuration and secret references
|-- operations/releases/sha256/    signed controller/agent packages
|-- releases/platform/sha256/      immutable platform role bundles and browser assets
|-- sources/objects/               media-typed source CAS (Rust/WASM/Rhai inputs)
|-- sources/receipts/              source ownership and publication receipts
|-- storage/                       local object-store mapping when external S3 is not selected
|-- data/services/                 bundled PostgreSQL/Iggy/other service data, when used
|-- state/deployment/{slots,journal}/ desired/observed rollout slots and restart journal
|-- state/operations/{slots,journal}/ operations-tool slots and restart journal
|-- state/instance.json            instance marker and identity
|-- work/static-distribution/      disposable build/materialization workspace
|-- cache/{deployment,module-runtime}/ rebuildable caches
|-- logs/                          instance logs or forwarding spool
`-- run/                           sockets, pid/lease files, and other ephemeral runtime state
```

WASM and Rhai are not copied beside the server executable. Their immutable
source objects and receipts live under `sources/`; admitted runtime payloads
and prepared-engine cache entries live under `storage/` and
`cache/module-runtime/` according to their content digests. PostgreSQL remains
the authority for which exact release is installed, enabled, serving, or
retained for recovery. Next applications remain external/manual consumers and
are not installed into or rolled back by this tree.

## Installation states

Main happy path:

```text
Draft
-> PreflightPassed
-> ConfigPrepared
-> DatabaseReady
-> SchemaApplied
-> SeedApplied
-> AdminProvisioned
-> Deploying
-> Verified
-> Completed
```

Error/operational states:

```text
Failed
FreshInstallCleaned
RecoveryRequired
```

`FreshInstallCleaned` is legal only before durable production state exists.
`RecoveryRequired` is the common operator terminal state; its receipt carries
the exact typed recovery action such as restore, forward repair, or containment,
and it is never reported as a code rollback result. The pipeline records bundle
pre-stage and pre-install recovery-boundary readiness
before `SchemaApplied`, then uses `Deploying` only for starting/switching the
already pre-staged roles.

## Current adapters and target topology

The server CLI parser was removed with the Axum cutover. `apps/server` hosts a
thin HTTP adapter; `rustok-cli install plan|preflight|apply|status` and
`rustok-cli seed apply` use the shared typed executor and SeaORM adapters. The
standalone apply adapter opens the target database itself, so a requested
database may be created before a CLI runtime database exists.

CLI and HTTP resolve `rustok_installer_persistence::InstallerDeployment` from
trusted runtime composition. A configured provider verifies exact preparation
and carries out the owner-controlled rollout. Unbound stock entrypoints report
`distribution_deployment_unavailable` before apply can create a job or mutate
the target. [Rollout integration](./implementation-plan.md#open-results)

### Iggy first-route installation boundary

The typed InstallPlan records the requested Events delivery in
`topology.event_delivery` (`outbox` by default or `iggy`). This is installation
intent, not the authoritative persisted runtime profile. The redacted plan
and receipts preserve the choice. The first-run wizard and HTTP setup use Outbox only; Iggy is a separate
post-setup install. The CLI can still explicitly validate a pre-admitted
journal using `--event-delivery iggy`; this does not install the connector.
Historical
`outbox_iggy` is not selectable. An Iggy request needs PostgreSQL and must not
request database creation. Iggy installation schema support is opt-in via
the existing `iggy-schema` feature, forwarded by the server and platform CLI.
This is also the explicit Iggy publisher feature for the persistence and
CLI adapters. Their standard Outbox builds do not request it.
A build without it reports `event_delivery_unavailable` in host preflight
and refuses apply before layout, job creation or database mutation.

For now standalone Iggy requires a pre-admitted target: explicitly provision
the Iggy schema, slot/publication, topology and required groups, then perform
[initial subscription preparation](../../../../crates/modules/rustok-iggy/docs/README.md#prepare-initial-subscriptions-before-publisher-startup)
before the publisher binds its route. The first publisher verifies the
inventory under actual slot ownership. Unbound checkpoints fence independent
writers. An exact pre-binding preparation retry is read-only; a conflicting
retry is refused rather than resetting offsets.

The shared SeaORM adapter verifies the requested migration inventory and
durable writer admission before installer sessions or owner-schema changes,
applies the selected owner-schema plan, and rechecks the writer before
seeding. Iggy must have open admission and durable generation-1 inventory
or released generation-2 authority. A mismatch never silently selects another
writer. This is a database admission check, not a live broker readiness probe.
Keep profile changes and administrative mutations quiescent during install.
Plan/preflight is offline and does not establish database readiness.

A reviewed native candidate with the optional Iggy Connector now stages a
deployment-pinned broker executable as a separate companion asset. It is not
present in an Outbox-only candidate. Signing this asset into the server role,
and materializing the admitted release, still require the native rollout
wiring. Artifact staging does not provision the journal, switch the delivery
profile, start the broker, or mark the module installed.

Automatic broker/slot provisioning, subscription creation, initial preparation
and publisher activation within the shared installer remain open. Integrate
them into the existing executor and host adapters, not a second installer
state machine. The existing distribution rollout availability gate also remains.

When Channel is in the target composition, the shared tenant setup step creates
an active `default` channel with the English source name `Default Channel` on an
otherwise empty tenant. This is baseline setup, even for `SeedProfile::None`,
not demo content. The Channel owner preserves existing channels and choices on
retry. No domain, API key, stock location, or other commerce-specific resource
is inferred by the installer.

The current adapters derive storage/work roots from the trusted instance-root
selection in the shared installer contract. Local CLI input may select any
directory, including `.` resolved against the invocation directory. The HTTP
wizard may display and consume a host-approved root but cannot inject an
unrestricted path. Independent installations use independent roots, database
authority, and object-store namespaces; a platform-specific path never enters
bundle or module identity.

An apply operation resolves local secret refs `env:<VAR>`, `file:<path>`,
`mounted-file:<path>`, `dotenv:<path>#<VAR>` and `dotenv:<VAR>`. External
backends such as `vault:*`, `kubernetes:*` and cloud secret managers remain
contract-level refs for `plan`/`preflight` and fail-fast on `apply` until an
external resolver is connected.

The HTTP adapter's asynchronous job identity is host-runtime durable: job status is stored in the server runtime database, not the target install database, so another replica can read the same job after submission. The job reserves its stable installer session ID before starting the executor, and the executor persists that exact session ID. The HTTP adapter treats the optional request lock-owner value as a diagnostic label only; the shared lock-owner builder sanitizes it and appends the stable session/job ID plus a fresh attempt UUID. The CLI and default apply options use the same builder, so independent attempts do not share a static owner string. The durable record stores a bounded optional success-output projection and a stable public failure message; detailed executor failures are not copied into the HTTP job payload. State, tenant-association and receipt writes compare the persisted owner and attempt generation. HTTP jobs heartbeat every 30 seconds; a five-minute heartbeat gap atomically moves a host job to `recovery_required`, and the single-active-job database guard continues blocking new applies. The status endpoint exposes the host job when the target session is remote, while the receipts endpoint returns a conflict rather than a misleading empty list if the session is unavailable through the runtime connection. This is not automatic resume, lease-expiry takeover, or remote effect reconciliation: the host job ledger and target session/receipts may be separate persistence boundaries, and no reconnectable target credential is stored. An operator must reconcile the actual target database before retrying. Completed and freshly cleaned sessions release the target-session gate; an unreconciled owner or `recovery_required` state does not. Installer lock TTLs remain bounded to 1–86,400 seconds (default 900). Monotonic attempt generations and owner fencing are implemented; resumable execution and effect reconciliation remain open.

The HTTP adapter publishes a thin wizard surface:
`GET /api/install/status`, `POST /api/install/plan`,
`POST /api/install/preflight`, `POST /api/install/apply`,
`GET /api/install/jobs/{job_id}`, and
`GET /api/install/sessions/{session_id}/receipts`. HTTP `apply` starts a
background job only when the host advertises an owner-controlled rollout
adapter; the UI must not duplicate migration, seed, or admin logic. With no
adapter, an authenticated HTTP apply returns `503
distribution_deployment_unavailable` before target binding or creating a job.
Real CLI apply reports the same blocker before reading the target plan; CLI
dry-run and preflight remain available for inspecting the report.

The topology contract distinguishes a one-role `monolith` from a distributed
deployment descriptor. Trusted CLI and HTTP hosts bind the selected
distribution revision/hash as a compatibility check and, before any apply,
must also bind the exact
`distribution_release_id`, OCI bundle-root digest, role-set digest, and exact
per-role artifact digests before
preflight and apply; a wizard never supplies those identities. They resolve
from the owner admission ledger or, only for a fresh target, a platform-signed
base-distribution receipt that also binds its public `preparation_id`. A
distributed role is single-purpose (`api`,
`admin_ssr`, `storefront_ssr`, `worker`, or `registry`) and may not claim
another role's surface.

Before any target mutation, the host also verifies the separately signed,
digest-pinned operations-tool release containing the external deployment
controller and node agent, including exact component/target digests and their
external protocol revision. These tools are installed by the host
provisioner/service supervisor and are not role-bundle contents or an
installer/candidate self-update. After bootstrap, their upgrade is the
`operations_tool_maintenance` class in the same canonical `rustok-modules`
operation ledger and fleet fence. The supervisor applies exact desired
assignments as a narrow executor, retains the predecessor tools, and reports
protocol-compatible convergence.

The production target sends the complete role and surface set through one
neutral distribution deployment request. `rustok-modules` owns one admitted
role-bundle release and one desired/observed rollout; the bound deployment
receipt contains per-node, per-role observations but creates no per-role
release head. Fresh bootstrap pre-stages the exact candidate bundle, verifies
its recovery boundary, creates the minimal owner schema, imports/revalidates
the signed receipt into the sole `rustok-modules` ledger, and only then applies
the remaining schema, tenant seed, and admin provisioning once. Build and
publication are never `install apply` dependencies. The independent per-role
Axum-to-`rustok-build` path has been removed. The typed installer now creates
one request and one receipt for the complete admitted bundle and requires
exact per-role observations. The server HTTP host ignores a client-supplied
bundle and resolves `RUSTOK_INSTALL_DISTRIBUTION_RELEASE_ID` through the
current admitted `rustok-modules` ledger. For a fresh target, the trusted host
instead requires both `RUSTOK_INSTALL_BASE_DISTRIBUTION_RECEIPT` and
`RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY`; it verifies the bounded regular
file, strict Ed25519 signature, signer-key digest, validity interval, immutable
bundle identity, and executable-composition match before binding the receipt
to the checksummed plan. Configuring this pair together with
`RUSTOK_INSTALL_DISTRIBUTION_RELEASE_ID` is rejected. The CLI accepts the same
environment inputs or matching `--base-distribution-*` options. The shared
executor validates the session ID and resolves both the database URL and the
administrator password before preparing the instance root or target database.
Missing or blank local secrets fail without a target session or recovery
requirement. Production also rejects known sample values after resolving
references; errors identify the affected setting without exposing its value.
Once prepared, the executor applies the minimal owner schema, imports the signed receipt
transactionally into the empty `rustok-modules` ledger, and only then runs the
remaining canonical migrations. HTTP and CLI keep the public key outside the
transport plan; the owner verifies it again, and exact replay uses one
deterministic instance/release idempotency key. The owner-controlled
deployment stage is mandatory for monolith and distributed plans, so a
successful apply always contains one deployment receipt rather than an
optional shortcut. Its desired/observed adapter remains a fail-closed
implementation gap.
See the
[implementation plan](implementation-plan.md) and the
[release and rollback plan](../../../../docs/modules/module-release-rollback-plan.md)
for ownership and rollout.

## Related documents

- [Hybrid installer ADR](../../../../DECISIONS/2026-04-26-hybrid-installer-architecture.md)
- [Installer topology composition identity ADR](../../../../DECISIONS/2026-07-12-installer-topology-composition-identity.md)
- [Module release rollback safety ADR](../../../../DECISIONS/2026-08-06-module-release-rollback-safety.md)
- [Module architecture](../../../../docs/architecture/modules.md)
- [Platform database schema](../../../../docs/architecture/database.md)
- [Installer implementation plan](implementation-plan.md)


### Demonstration data

The installer allows explicit demo opt-in independently of admitted module
selection and seed profile: the setup checkbox and CLI `--import-demo-data true`
set the explicit `InstallPlan.import_demo_data` flag. The wire/CLI default is
false in all environments. A fresh first-run browser wizard suggests the Demo
environment, Content composition and a checked import box; the operator can
clear it for an empty installation. The build must be reviewed before apply;
changing presets does not change the demo choice, and entering Production
clears the checkbox. A production installer may explicitly opt in under Minimal
without weakening its secret, deployment, or administrator requirements. The
legacy Dev seed profile is still rejected in production; older non-production
Dev plans continue to request sample content. The redacted plan checksum
binds the effective demo intent before any target writes. Seed and administrator
stages do not enable unrequested modules or create a fixed-password
demonstration principal.

After the admitted distribution is deployed and the tenant, real administrator
and effective modules are verified, the native demo adapter projects the
built-in Starter onto exactly those enabled owners. The durable `demo` receipt
records eligible owners and owner-level counts. An empty eligible set (e.g.
Core or Digital builds with no content provider) is explicitly recorded as
`no_supported_demo_content`. Missing owner providers or failed imports enter
the existing RecoveryRequired state; no successful finalization is fabricated.
This is not evidence of completed mount/recovery/cleanup or full physical build
download; the outstanding preset and owner receipt gates remain open.


### Named build inputs and the release hand-off

The installer composition catalog exposes Core, Content and Digital Case from the
checked-in native build inputs. Core membership is mandatory. Content and Digital
Case may be combined; additional functional presets are independent explicit
roots. The existing manifest owner resolves their union and validates package
versions, dependencies, co-requisites and the requested build topology. The
demo-data checkbox remains independent of every build choice.

The preview provides the exact reviewed candidate manifest as TOML when the
native build policy accepts it. Save this as a separate manifest and pass it to
the existing release composition resolver via `RUSTOK_MODULES_MANIFEST`; do not
overwrite the serving manifest. The setup wizard neither executes a shell nor
publishes or admits a build. An independently authorized signed release must be
built and bound to the host before Apply, and the wizard must review the exact
admitted composition again. See [native build and release hand-off](../../../../docs/architecture/distribution-profiles.md#4-native-builds-and-the-installer-hand-off).


#### Prepare the native artifact pair

On a provisioned build host, save the exact exported TOML and copy the SHA-256
displayed by the wizard. For the supported monolithic Core/Content/Digital Case
combinations, run:

```sh
python3 scripts/build/prepare-installer-build.py \
  --manifest /absolute/reviewed-modules.toml \
  --manifest-sha256 "$REVIEWED_SHA256" \
  --output-dir /absolute/new-prepared-build
```

Use `--plan-only` to check the input and resolve server and CLI features without
linking. The real preparation requires the reviewed release target to match the
build host. It builds the server and CLI separately with locked dependencies,
checks their offline composition identities and the selected module membership,
and records the exact staged bytes and artifact digests in
`unsigned-build-evidence.json`. It never signs, publishes, writes the installer
database, or declares an artifact admitted. The existing signed first-install
controller must independently authorize and bind these artifacts before Apply.
Embedded UI or arbitrary custom provider selections remain on the separately
reviewed native release builders; this helper refuses to silently substitute a
broader CLI.
