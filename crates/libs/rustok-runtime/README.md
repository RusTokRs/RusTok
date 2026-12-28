# rustok-runtime

## Purpose

`rustok-runtime` owns small host runtime helpers used while moving server and module
adapters away from framework-specific runtime contexts.

## Responsibilities

- Provide the neutral import surface for host runtime access helpers.
- Poll every registered work source even when another source fails; claim and
  completion failures are logged and the first error is returned after the pass.
  A failed pass may therefore still have completed work from other sources.
- Keep typed shared-handle lookup errors consistent across backend adapters.
- Keep executable runtime helper code outside `rustok-api` as the API contract crate is
  reduced back to stable contracts.
- Own the single portable instance-layout contract used by installer, server,
  CLI, deployment agents, workers, and runtime adapters.
- Resolve `RUSTOK_INSTANCE_ROOT`, prepare the owned root restart-safely, and
  reject paths that escape it when executable adapters derive local subtrees.
- Own the common trusted native-process execution primitive used by the
  deployment agent and Modules storage maintenance. Retain the standard OS
  child before async pipe registration, hold the exact stop capability,
  reject live residual Linux group members on clean exit, and transfer
  abandoned unreaped children to the prestarted independent reaper.
  Callers remain responsible for executable authorization, command arguments,
  credentials, deadlines and external effects.
- Provide the node-local static-role materialization primitive: it rehashes
  already pre-staged bytes, creates an immutable digest-addressed role
  directory, and records a non-authoritative restart receipt. An already
  materialized role can be rehashed and reused by a new operation with a
  separate journal; only an unfinished copy is tied to its original operation.
  It never pulls
  a registry, interprets a tag, selects a release, runs DDL, or starts an
  arbitrary command.

## Entry Points

- `HostRuntimeContext`
- `RuntimeComposition` for host-neutral DB, settings and typed-handle composition.
- `RuntimeComposition::from_environment` for the CLI bootstrap (`RUSTOK_DATABASE_URL` or
  `DATABASE_URL`, optional `RUSTOK_SETTINGS_JSON`, and `RUSTOK_INSTANCE_ROOT`).
- `RuntimeComposition::instance_root`, `RuntimeComposition::instance_path`, and
  `resolve_instance_root_from_environment`.
- `InstancePlacement`, `InstanceLayout`, read-only
  `inspect_instance_layout`, `bind_instance_placement`, and
  `prepare_instance_layout`. Runtime inspection never claims an unprepared
  directory; installer binding is the only ownership transition. Instance
  and pending-marker IDs must be non-nil and exact. Marker reads are bounded
  regular-file reads, and ambiguous or redirected markers/managed directories
  are refused before promotion. An existing or pending ancestor instance
  excludes a nested root. This precondition preserves foreign files and does
  not perform automatic cleanup or claim protection against a concurrent
  noncooperating administrator replacing directory components.
- `verify_native_artifact_digest` rehashes a provisioned local artifact without
  writing, launching it, or proving an existing process identity.
- `RoleMaterializationRequest`, `materialize_role`, and
  `RoleMaterializationReceipt` for the narrow deployment-agent filesystem
  boundary.
- `native_process::OwnedNativeChild` (Unix/Windows): original-child
  ownership, asynchronous pipe adaptation, non-reaping exit observation
  and bounded force settlement. Local Cargo authoring explicitly opts into
  stderr capture and retains the original child until both output streams
  complete. Queued local Cargo/Trunk uses ordinary inherited logs and the
  same exact child owner under its workspace-local launch fence.
- `db_clone`
- `require_shared`
- `RuntimeHandleError`

## Interactions

- Depends on `rustok-api` for the current `HostRuntimeContext` contract and keeps settings as a
  host-neutral JSON snapshot rather than depending on server configuration types.
- Enables only the neutral `rustok-api/runtime` feature; it does not pull Axum or
  Async-GraphQL into module owners that consume runtime helpers.
- Is consumed by server/module adapters for typed runtime lookups.
- Does not own HTTP routing, CLI, FBA provider metadata, domain services, or UI transport.
See [CRATE_API.md](CRATE_API.md) for the formal public API surface and contract invariants.

See [docs](docs/README.md).


## Known Limitations / Pending Implementation

Native process ownership is local evidence only. Linux parent-thread-death
SIGKILL stops the direct process, not forked descendants; group inspection
requires trusted cooperating processes and visible proc entries. The
dedicated reaper cannot supply clean drain evidence. Other Unix hosts use
the pinned process group for failure signaling and direct leader
observation, without Linux's membership inspection. Windows direct-child
control does not establish Job Object tree containment; an escaped pipe
holder can also outlive a cancelled blocking pipe adapter. Host freeze,
escaped processes, credential revocation and provider effects remain
separate deployment responsibilities.

The shared `NativeStartupProbe` starts a verifier from a private verified
role snapshot using the existing owned-process supervisor. It clears the
inherited environment, bounds its nonce-bound response, and separates
cancellable observation from confirmed child settlement. Consumers retain
responsibility for authorization and interpretation of process-only evidence.
The trusted pre-layout installer can privately snapshot its independently
authenticated staged executable without manufacturing a materialization
journal. The live assignment path still requires the actual role and journal;
both use the same digest-bound private image and child supervisor.
