# rustok-runtime / CRATE_API

## Role
Host runtime foundation helpers providing neutral composition of database handles, settings, instance filesystem layouts, role materialization, and module payload caching.

## Public modules
- `deployment`: Node-local static role materialization and restart receipts.
- `layout`: Portable instance layout resolution, path containment, and placement bindings.
- `module_cache`: Content-addressed module payload cache and artifact preparation.
- `native_process` (Unix/Windows): shared original-child ownership, exact
  stop capability and asynchronous pipe adaptation for trusted host commands.
- `update_control`: strict private managed-process frame encoding. The
  renewable Recovery serving admission uses the distinct `Y` frame, not the
  Update `Q` frame or temporary Recovery `X` frame.

On Windows, `bind_exclusive_listener` uses Winsock's exclusive address option
before binding. The host uses it for HTTP serving and the local candidate
preflight. Native executable snapshots require a volume with persistent
ACLs and pin the rehashed file against mutation until cleanup.

## Primary public types and functions
- `pub struct RuntimeComposition`: Host-neutral DB connection, settings snapshot, and instance root container.
- `pub struct InstanceLayout`, `pub struct InstancePlacement`: Portable filesystem layout descriptor and binding.
- `pub fn inspect_instance_layout(path: &Path) -> Result<InstanceLayout, InstanceLayoutError>`
- `pub fn bind_instance_placement(path: &Path, marker: InstancePlacement) -> Result<InstanceLayout, InstanceLayoutError>`
- `pub fn prepare_instance_layout(path: &Path) -> Result<InstanceLayout, InstanceLayoutError>`
- `NativeArtifactStage::begin` / `append` / `finish`, `VerifiedNativeArtifactStage::publish`, `verified_native_cache_entry`: bounded private incremental download and atomic no-replace publication into the existing deployment cache. Require exact prepared layout, byte length and digest; reject unexpected entries. No authority or role mutation is implied.
- `pub fn materialize_role(layout: &InstanceLayout, req: RoleMaterializationRequest) -> Result<RoleMaterializationReceipt, RoleMaterializationError>`
- `verify_materialized_role(layout, request)`: read-only rehash and exact operation journal verification. Missing/mismatched journals and bytes refuse; receipt reads are bounded at 64 KiB; no repair or new operation receipt is created.
- `pub fn materialize_module_payload(req: &ModulePayloadMaterializationRequest) -> Result<ModulePayloadMaterializationReceipt, ModulePayloadCacheError>`
- `pub fn record_prepared_module(root: &Path, manifest: &ModuleManifest) -> Result<PreparedModuleCacheReceipt, ModulePayloadCacheError>`
- `pub enum RuntimeHandleError`: Typed errors for missing host context or invalid instance-relative paths.
- `pub enum RuntimeCompositionError`: Configuration, database, and root resolution errors.

## Native process ownership

`native_process::OwnedNativeChild::spawn` starts a caller-authorized standard
command, not an owner admission. On Linux it configures a private process
group and parent-thread-death SIGKILL before exec. It owns the standard
child before async pipe conversion. `NativeSpawnError` distinguishes OS
launch failure, confirmed forced settlement after setup failure and unknown
settlement. `spawn_with_stderr` explicitly enables a second output pipe
for local authoring without weakening the default role/maintenance contract.
`observe_exit` observes without reaping so a caller can join both bounded
output streams under its original deadline and still force the pinned
group. `wait` rechecks evidence before final reap and rejects executing
Linux residual members. Other Unix hosts have group signaling and
direct-leader observation, not Linux's group-membership proof. `terminate`
is failure cleanup, not clean evidence. A prestarted independent reaper owns abandoned
unreaped handles after signal detachment without blocking Tokio workers.
Windows uses the duplicated exact direct-process handle. Borrowed Tokio
children remain their caller's spawn responsibility. No process result
authorizes a deployment, an external side effect or credential issuance.

`ManagedCoreStartupStage` and `ManagedCoreStartupFailure` define bounded
nonzero exit codes (19–33) for the executable's `native-managed` command.
A code identifies the last entered startup phase, not the underlying error or
an admission receipt. The first-install supervisor may decode the exact
child's confirmed exit using `from_exit_code`; unrelated process exits and
signals have no stage. The executable does not propagate raw configuration,
database, or credential-bearing error details through this diagnostic.

## Contract invariants
- **Filesystem containment**: Instance-relative path resolution (`instance_path`) strictly rejects traversal (`..`), empty components, or escapes outside `RUSTOK_INSTANCE_ROOT`.
- **Digest-addressed immutability**: Role and module materialization verify SHA-256 digests and create immutable directories; they never pull network registries or execute arbitrary commands.
- **Fail-closed inspection**: Unprepared instance directories are never automatically claimed by inspection; binding requires explicit placement transition.

## Errors
- [`RuntimeHandleError`]: Returned when host context or requested shared handle is absent.
- [`RuntimeCompositionError`]: Returned when environment settings or database connectivity fail.
- [`InstanceLayoutError`]: Returned on path escape or layout corruption.
- [`RoleMaterializationError`]: Returned on digest mismatch or filesystem I/O failure.
- [`ModulePayloadCacheError`]: Returned on cache payload verification failure.

`RuntimeComposition::map_host` enriches an existing typed host without changing
settings or instance placement. A database-free runtime remains database-free.

## Module-work scheduling

- `ModuleWorkRegistrations` composes module-owned work into one `ModuleWorkScheduler`.
- Source/handler pairs retain their existing durable claim and completion contract.
- `ModuleWorkPoller` is a bounded poll/drain adapter for owners with existing
  durable multi-operation sweep and recovery logic. The runtime supervises
  each independent poll lane from one cadence, never overlaps a lane locally,
  and stops polling before joining accepted work and draining owners.
- Both registration forms share the worker slug namespace and opt-outs.
  Owners must fence effects durably across hosts; polling alone is not a lease.
- `run_once` performs a manual pass; use `run_until_stopped` for managed lifecycle.

- `NativeStartupProbe` (Linux/Windows): shared process-only challenge from an
  exact private `NativeRoleProbeSnapshot`. The caller supervises live
  authorization during `observe` and calls `settle` before accepting a
  bounded, nonce-matched response. This is not a health/readiness receipt.
  `snapshot_native_role_for_probe` requires the exact materialized role and
  journal; `snapshot_staged_native_role_for_probe` is the trusted first-install
  pre-layout entry point for an independently authenticated exact staged
  executable. Both reuse the same private copy-and-verify implementation;
  neither selects authority or creates deployment state.
