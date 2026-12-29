# rustok-module-build-transport / CRATE_API

## Role

`rustok-module-build-transport` provides typed mTLS gRPC client and server adapters for the owner-owned ports:
- `rustok_modules::ModuleBuildWorker` (untrusted module Rust builds)
- `rustok_modules::ModuleStaticDistributionExecutor` (static storefront distribution packaging)

The crate contains the single current protobuf framing definitions (`proto/rustok/module_build/module_build.proto` and `proto/rustok/static_distribution/static_distribution.proto`) plus control-plane client and worker-side server adapters. The separate current native owner protocol is `proto/rustok/native_owner/native_owner.proto`.
It operates strictly as a transport boundary:
- Default client/transport code has **no Cargo binary execution capability**, **no CAS/filesystem access**, and **no database client**. The optional `native-owner-host` feature composes owner-side Modules services using owner-provided CAS and database configuration; enable it only in the trusted host.
- It provides **no plaintext or unauthenticated fallback**; connections require mutual TLS (`connect_with_tls`) with client certificates, CA roots, and worker domain validation.
- It exposes readiness probes (`check_readiness`) so callers only dispatch to workers whose runtime policy and credentials are fully verified.

## Public surface

### Public modules

- `client`: `GrpcModuleBuildWorker` client implementation wrapping tonic gRPC channel with thread-safe `Mutex`.
- `distribution_client`: `GrpcStaticDistributionExecutor` client implementation wrapping tonic gRPC channel.
- `server`: `ModuleBuildGrpcService` worker-side gRPC server implementation bounded by `WorkerAdmission`.
- `distribution_server`: `StaticDistributionGrpcService` worker-side gRPC server implementation with work item validation.
- `module_build_proto`: Protobuf definitions and generated tonic client/server for `rustok.module_build`.
- `static_distribution_proto`: Protobuf definitions and generated tonic client/server for `rustok.static_distribution`.

### Primary public types and re-exports

- `GrpcModuleBuildWorker`: Owner-side client adapter implementing `ModuleBuildWorker`.
- `GrpcStaticDistributionExecutor`: Owner-side client adapter implementing `ModuleStaticDistributionExecutor`.
- `ModuleBuildGrpcService<W>`: Worker-side gRPC service adapter implementing `ModuleBuildService` for `W: ModuleBuildWorker + ModuleBuildWorkerReadiness`.
- `StaticDistributionGrpcService<E>`: Worker-side gRPC service adapter implementing `StaticDistributionBuildService` for `E: ModuleStaticDistributionExecutor + ModuleStaticDistributionExecutorReadiness`.
- `ClientTlsConfig`: Re-exported from tonic for mTLS endpoint configuration.

## Wire Protocol & Framing

- **Transport:** HTTP/2 over mTLS with ALPN.
- **Framing:** Protobuf message envelopes carrying UTF-8 JSON payloads (`module_build_request_json`, `module_build_result_json`, `work_item_json`, `outcome_json`) to retain Rust-owned domain types and structural validation across RPC boundaries.
- **Status Codes:**
  - `InvalidArgument`: Malformed JSON or failed domain validation.
  - `FailedPrecondition`: Worker-side build policy violations or compilation rejections.
  - `Unavailable`: Worker transport disconnection or server admission permit starvation.
  - `Internal`: Response serialization failures.

## Minimum Contract Set

### Input DTOs/Commands
- `ExecuteBuildRequest`: Protobuf envelope carrying UTF-8 JSON encoded payload (`module_build_request_json` with `execution_fence_json`, or static distribution `work_item_json`).
- `ReadinessRequest`: Empty probe request triggering runtime readiness checks on the worker daemon.

### Domain Invariants
1. **Strict Mutual TLS Enforcement**: The only public connection constructor is `connect_with_tls(endpoint, tls_config)`; unencrypted or unauthenticated transport is strictly prevented.
2. **Admission and Concurrency Protection**: Server execution handlers acquire `WorkerAdmission` permits prior to invoking underlying build execution.
3. **No In-Process Cargo Compilation**: The transport crate has zero direct access to Cargo, compilers, or child processes; all execution is performed by the worker behind the gRPC boundary.
4. **Preflight Domain Validation**: Static distribution work items are validated (`work_item.validate()`) before dispatching to the executor.
5. **Deterministic Protobuf Generation**: Built via `build.rs` leveraging `protoc-bin-vendored` for hermetic builds across all environments.

### Events / Outbox Side Effects
- None; the transport crate acts as an RPC bridge and does not interact with the transactional outbox or emit domain events.

### Errors / Failure Codes
- `ModuleBuildProtocolError::Transport`: Propagated on transport-level failures, connection drops, or malformed responses.
- `ModuleStaticDistributionExecutorError`: Mapped to gRPC `Status` (`Unavailable` for transport errors, `FailedPrecondition` for policy rejections).
- `tonic::Status`: Standard gRPC error status returned by server implementations.

## Verification & Test Coverage

Verified via:
- Manifest standardization assertions in `src/contract_tests.rs`.
- Wire envelope and protobuf message structure tests.
- Status code mapping tests (`ModuleStaticDistributionExecutorError` -> `tonic::Status`).
- Scoped verification: `cargo test -p rustok-module-build-transport`.
- Scoped linter: `cargo clippy -p rustok-module-build-transport --all-targets`.
- Gatekeeper verification: `python scripts/verify/verify-remediation-gate.py`.


For module builds, `ExecuteClaimedBuild` executes the owner-issued claim;
`RecoverCompleted` reads only the existing terminal receipt. Both require
an exact validated fence and return it alongside the result; the client rejects
a missing or different fence. Uncertain outcomes map to reconciliation, not
an instruction to replay execution.

## Native owner transport

`native_owner::GrpcNativeBuildOwner` is the worker-side HTTPS/mTLS client
for claim, renew, reserve/check/record server, prepare/recheck bundle and admit bundle.
Server reservation pins the exact attempt and canonical inventory at the owner;
check requires the same durable reservation, independent server grant and live
lease. Both replies match the intent digest and carry no signing credential.
`NativeBuildOwnerGrpcService` requires the TLS leaf fingerprint and separate
admission bounds for normal RPCs and renewal; configure the listener message
ceiling to `NATIVE_OWNER_MAX_MESSAGE_BYTES` (4 MiB).
The client uses per-call deadlines and independent channel clones. The wire
types are a checked worker description, exact immutable artifact references,
assignment ID and a bounded owner ticket; they do not convey an actor,
database configuration, credentials, role/policy verdict or sealed permit.

With the host-only feature, `NativeBuildOwnerHost` takes the existing trusted
`ModuleControlPlane`, verifier and CAS. `NativeOwnerPeerResolver` maps the
actual TLS peer into a worker ID/transactional authorizer and resolves a
release assignment to the host-owned command context. The adapter rechecks
the mapped worker on every owner authorization. A bounded ephemeral ticket
stores the sealed permit on the host; the immutable owner bundle intent
binds one worker-generated attempt UUID to the exact qualified payload and
authority across host restart. Recheck binds the peer/request/payload,
durable reservation and current grant/lease. Admission independently verifies
signed evidence and requires the saved attempt;
exact replay uses the original command rather than an old ticket.
An expired or lost ticket fails recheck. No worker-side database or activation
operation is part of this protocol.

Targeted host fixture:
`cargo test --locked -p rustok-module-build-transport --features native-owner-host --lib native_owner`
(exercises real TLS and SQLite owner services with local signed synthetic
evidence; not production OCI/KMS or deployment).


The separate `rustok-native-release-worker` executable consumes the
`GrpcNativeBuildOwner` client, with the shared worker server/lease journal
and native publication pipeline. It checks the exact owner receipt before
signing and uses `recheck_bundle` at each external bundle boundary. A
durable signed admission command replays directly without a prior ticket.
The owner host must still be provisioned with a trusted deployment resolver
and mTLS listener; the worker never instantiates the host-only feature.


The `native-owner-host` feature now includes
`RegistryNativeOwnerResolver` over the owner database's
`NativeOwnerAuthorityRegistry`. Preliminary peer/context resolution is
not authorization. Its authorizer locks the current peer/assignment
and rechecks exact lease/publication/release identity, expiry and distinct
grants within the actual owner transaction. The explicit operator
`authorize` command provisions or compare-and-sets current assignments
and peer bindings; the mTLS listener has no such RPC. Host-only
`launcher::NativeOwnerHostConfig` and
`serve_native_owner_host` compose real strict OCI and pinned public-key
Cosign verification, receipt services and independent renewal admission.
The default worker client has no host executable feature or operator DB
configuration. No serving/install action is included.

The host-only operator `authorize` command supports `approve_install` and
`revoke_install` for an independent exact target-bound grant. The
`prepare-install` executable action uses the same strict verifier and
`NativeReleaseInstallService`; it rechecks the actual immutable native
admission and current grant after verifying all evidence and layer bytes.
The same live grant monitor and database-clock deadline bound all preflight
source/signature/evidence reads before a sealed selection exists. Withdrawal
or expiry aborts verification even if the external reader stalls. The worker wire protocol exposes no installation grant or installation
operation. Output is a read-only binding, not an activation or install receipt.

`stage-install` composes the same independently sealed preflight with
`NativeReleaseInstallService::stage_executables`, on an explicit existing
instance root. Only the exact target UUID marker is accepted. It fetches the
signed executable layers and installs inert verified cache entries with no
role, lifecycle, or process mutation. A stalled registry transfer is cancelled
when the current independent grant is withdrawn or expires; the private
staging guard drops without publishing. The printed binding is not a grant.

`materialize-install` consumes the exact already staged inventory and emits the
existing runtime role preparation receipts. The operator's pinned request,
current sealed selection, exact prepared target and signed selected role set
are the only inputs. The payload digest names the local bundle and the
installation command UUID names the operation journal. It prepares but never
starts or admits a rollout; no role/operation ID is accepted from worker RPC.

`probe-install` uses the same pinned installation configuration and exact
target. It re-verifies every prepared role and companion, launches only the
shared offline startup challenge with the current independent grant, matches
the response against the signed test composition, and explicitly settles the
child. It returns process-only evidence, never health or a rollout admission.

`prepare-local-install` uses the same pinned preflight once, stages the
complete signed inventory, materializes exactly the selected roles and then
performs the offline probe. The aggregate `NativeReleasePreparedTarget`
reports the binding, existing role receipts, exact distribution evidence
and fresh process-only response
for that one reviewed target; it is not accepted as an authorization input.
A failed stage returns no aggregate. Cleared/private probe state and inert
cache/journal replay follow the individual stages; no migration, seed,
rollout, health or serving activation is performed.

`verify-bootstrap-install` reads the existing signed first-install receipt
and independently provisioned public key from
`RUSTOK_INSTALL_BASE_DISTRIBUTION_RECEIPT` and
`RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY`. It matches the actual immutable
OCI bundle, combined signed build evidence, test reference, selected roles,
source/toolchain/target and signed composition against the sealed independent
native grant; re-observes the prepared target offline; and returns only the
existing receipt digest if both signature/time and grant remain valid. It
never imports the receipt or grants the installer authority.

`verify-imported-bootstrap-install` additionally reads the actual existing
target owner ledger through `RUSTOK_NATIVE_INSTALL_TARGET_DATABASE_URL`
(provisioned independently of the builder/owner connection). It requires
the exact signed receipt already imported by the existing installer under
the target instance UUID, and verifies the current release and full stored
preparation/admission before and after the actual offline probe; then
rechecks the live native grant and receipt. It returns the existing static
distribution binding only, not authority or an activation.
