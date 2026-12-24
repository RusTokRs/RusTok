# rustok-build

For full public interface and contract definitions, see [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-build` owns immutable platform build-plan construction, queued build
execution, and read-only build-history contracts. It owns no production release
head, deployment, activation, or rollback authority.

## Responsibilities

- Define the build SeaORM model, status state machine, execution plans,
  runtime-mode intent, and executor reports.
- Deduplicate successful builds by the complete immutable execution identity, including selected artifact identity, compiled profile, and runtime mode, rather than module manifest alone.
- Reuse queued, running or completed native candidates by the same immutable
  candidate identity, independently of the operator command receipt.
- Build and execute trusted local Cargo/Trunk commands under the shared runtime child owner, bounded command deadline and workspace launch fence.
- Execute queued build plans through explicit build-event ports.
- Carry explicit Cargo feature selections into Cargo and Trunk invocations.
  Build managed embedded admin assets before compiling the server that embeds them.
- Own bounded build-history and active-build reads so transports do not query
  build persistence entities directly.
- Expose the read-only `BuildControl`/`SharedBuildControl` port and map
  persistence into the framework-neutral `PlatformBuildSnapshot`.

## Interactions

`apps/server` composes build history and event delivery. `RoleBuildPlan` binds
compiled surfaces to `BuildRuntimeMode`. The
`rustok-static-distribution-worker` alone publishes the complete immutable role
bundle; `rustok-modules` alone admits it and owns desired/observed rollout,
serving selection, direct-predecessor recovery, and retention. Runtime
materialization is derived from `rustok-runtime::InstanceLayout` under the
operator-selected `<instance-root>`; this crate never selects a deployment
directory.

See [docs](docs/README.md).

### Candidate release input

`BuildService::read_candidate_release_input` reads a queued, running, or completed
composition candidate and revalidates the target snapshot and execution plan.
It returns metadata and the SHA-256 of exactly the TOML bytes produced by
the local executor's renderer. It neither claims a build nor checks serving
freshness. The exported snapshot is not an artifact attestation.


### Native candidate CAS overlay

`BuildCandidateReleaseInput::publish_native_candidate_overlay` packages only the
raw `modules.toml` and its binding to the build ID, request hash, serving-base
identity, target identity, and pinned platform code digest. It writes one
deterministic source-CAS object and never runs a tool from that object.
`load_native_candidate_overlay` requires the expected binding and overlay
digest from the caller's authority, validates the fixed contents and manifest
hash, and returns only the TOML bytes. The CLI uses the validated durable
candidate to reconstruct the expected binding when exporting from CAS.

### Known Limitations / Pending Implementation

The local command fence blocks automatic reuse of a workspace after interrupted
execution; see [operator recovery](docs/README.md). It is not a security
sandbox, cross-host lock, whole-tree containment or DB crash-recovery lease.

The overlay and its CAS receipt grant no release authority. The signing worker
still lacks a trusted admission path that pins the reviewed code and exact
overlay, builds the selected native roles and Leptos inputs, and returns the
verified role-bundle evidence required for activation.
