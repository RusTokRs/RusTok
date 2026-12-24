# rustok-artifact-node-agent / CRATE_API

## Role

`rustok-artifact-node-agent` is the independent node-local materialization, readiness, and execution-slot supervisor for dynamic RusToK module artifacts.
It connects to the central cluster control plane via mTLS (`rustok-artifact-node-transport`), claims assigned artifact deployments for its designated node, retrieves verified payloads from content-addressed storage (CAS), stages them into local runtime cache directories, and runs comprehensive readiness gates.

The agent operates under strict architectural isolation boundaries:
- It maintains **no database client**, **no secret-store access**, **no tenant topology mutation capability**, and **no server-side business logic**.
- It communicates with the node controller exclusively via mTLS gRPC over `rustok-artifact-node-transport`.
- It executes untrusted Rhai scripts only via an out-of-process sandbox (`rustok-sandbox-transport`) and validates WebAssembly components via `wasm-tools`/wasmtime runtime checks.
- It supervises side-by-side execution slots (`Slot A` and `Slot B`) enabling zero-downtime traffic switching with retained hot-standby predecessor slots.
- It runs an out-of-process node watchdog (`NodeWatchdog`) providing automatic, single-attempt rollback upon candidate crashes or probe threshold failures.
- It models fenced worker generation handoffs (`FencedWorkerGenerationCoordinator`); the supervisor and rollout owner must enforce them.

## Public surface

### Public modules

- `config`: Environment configuration parsing and bounds validation (`ArtifactNodeAgentConfig`).
- `slot_supervisor`: Side-by-side execution slot supervisor, HTTP/SSR cutover coordinator, and fenced worker generation coordinator.
- `watchdog`: Outside-candidate observation watchdog, health probe tracking, and automatic crash recovery receipts.

### Primary public types and traits

- `ArtifactNodeAgent<C, M>`: Main daemon loop claiming assignments, maintaining conservative monotonic local deadlines from database-issued claim/heartbeat windows via background heartbeats, reporting forward preparation, and periodically refreshing Healthy/Active evidence without authoring Active. It verifies exact report receipts, retries an unavailable monitor once, and yields between monitor iterations.
- `ArtifactNodeAgentConfig`: Environment-derived configuration for controller and sandbox endpoints, node identity, storage runtime, and polling intervals.
- `ArtifactNodeAssignmentController`: Async trait abstracting assignment claiming, heartbeat lease renewals, and report submissions.
- `ArtifactNodeMaterializer`: Async trait abstracting payload download, local materialization, and runtime readiness verification.
- `StorageArtifactNodeMaterializer`: Production materializer combining CAS blob storage, instance filesystem layouts, and sandbox execution workers.
- `NodeArtifactPreparation`: Verified artifact preparation descriptor containing immutable SHA-256 `runtime_fingerprint`.
- `ArtifactNodeMaterializationError`: Typed error distinguishing retryable infrastructure errors from terminal payload/policy failures.
- `ArtifactNodeAgentError`: Typed top-level agent lifecycle and communication errors.
- `DeploymentSlot`: Enum representing node-local execution slots (`SlotA`, `SlotB`).
- `SlotState`: Lifecycle state of an execution slot (`Empty`, `PreStaged`, `Serving`, `Standby`).
- `SlotSupervisor`: State machine managing transitions and traffic switching across Slot A and Slot B.
- `HttpSsrSwitchingCoordinator`: In-memory proxy target model; it does not route requests, admit traffic, or implement production cutover.
- `FencedWorkerGenerationCoordinator`: Local handoff state; binds the prepared generation and rollback predecessor and rejects reuse of admitted generations. A host must separately enforce these decisions and confirm process drain.
- `NativeReadinessObserver` (Linux and Windows): Reads the exact supervised native child's loopback readiness under an owner-issued lease. Can send an explicit `ok` as `Healthy` on that same lease; returns the owner receipt without authorizing activation.
- `ManagedFirstInstall` (Linux and Windows): Owns the exact first-install child, private control pipe and exclusive local launch fence. The bounded probe can report `Healthy` and drain without activation. `supervise_local_ingress` consumes the child and a distinct bound IPv4 loopback listener, verifies readiness via the actual ingress, and records `Active` only for that local topology. It publishes the live owner lease's conservative local deadline to every ingress task, including all heartbeats during observation. The exact Healthy-to-Active claim transfer must complete inside the previous deadline; the same database expiry never extends the local budget. If the supervisor is awaiting an RPC, the existing bounded ingress still expires independently. A dedicated task owns the sole control writer from before W admission through Prepared/Healthy/Active; the retained Prepared lease is renewed through health reporting and the exact Healthy claim must be obtained within its incumbent window. Deadline expiry or cancelled admission drops stdin and requests ordinary host shutdown. Planned drain first joins ingress, then obtains an exact acknowledged EOF within both the live control and stop deadlines, then proves native exit. Unsolicited EOF, uncertain writes and failure cleanup do not clear the fence. It withdraws ingress before draining. No public ingress, restart takeover, replacement or recovery authority is granted.
- `ManagedFirstInstallTermination` separates confirmed OS exit from errors revalidating the owner lease or publishing the stopped observation. A trusted in-process supervisor can send that exact `ManagedNativeExit` through the separately authenticated `NativeDrainReporter`; it is not a launch grant or a serialized restart token.
- `ManagedNativeDrain` (Linux and Windows): Borrows the exact tracked serving child and its verified snapshot, then returns local evidence only after a successful process exit. On Linux the caller must launch the child as its own process-group leader (e.g. `Command::process_group(0)`); drain inspects the original group while the leader is still waitable. Observed executing members invalidate clean drain, are forcibly terminated within a bound, and cannot become a clean receipt on retry. Public timeout permits another wait on the same tracked child; abandoning a requested drain signals the exact owned group. Stock managed supervisors preserve the launch fence on failure. Windows keeps the direct-child contract, not tree proof. Planned stop checks its original monotonic budget immediately before EOF. Does not grant worker or traffic admission.
- All stock managed native children use the canonical `rustok-runtime` native process owner and retain one process ownership guard. Closing the sole writer arms a separately scheduled 15-second grace timer; it can force the pinned Linux process group or duplicated Windows direct-process handle even without supervisor polling. The guard serializes signal intent with final nonblocking reap and abandonment, exposes only pipe extraction and non-reaping Linux observations, and disallows clean evidence once forced. The timer never reaps or publishes a receipt. The shared stock Linux native command builder installs parent-thread-death SIGKILL before exec and rejects a changed parent PID or installation error; sudden spawning-thread/agent death stops the direct trusted role, not forked descendants. Trusted roles must not clear the setting or change credentials/execute privileged images that clear it. No new receipt or launch authority follows. Linux kernel cgroup/Windows Job Object containment, live freezes and whole-host failure remain separate.
- Managed first-install and successor launch fences latch the first spawn attempt before OS creation; a failed/uncertain spawn retains the fence, and the same fence cannot spawn twice. All stock native role modes own the original standard child before any async pipe conversion. A partial setup error attempts bounded forced settlement, distinguishing confirmed forced stop from uncertain cleanup. The prestarted independent abandonment reaper accepts only exclusive original handles after the signal guard is detached, polls unreaped children, and never authorizes clean drain. Externally borrowed Tokio children still require caller ownership of spawn and settlement.
- The local ingress guard uses terminal withdrawal and joins every admitted forwarder before confirming closure. Cancellation or failed close cannot settle a clean stop or release a successor fence. Linux group observation and task joins do not prove escaped descendants, Windows process-tree containment, unobserved host failure or remote-effect quiescence.
- `NativeDrainReporter`: Sends verified process-exit evidence with a drain-only mTLS identity and validates the returned owner receipt. It does not issue launch or traffic permissions.
- `NativeDrainReporter::wait_for_dispatch` obtains a short, exclusive `NativePlannedDrain` via the drain-only controller connection. The stock first-install supervisor consumes it only with explicit `maintenance_drain` configuration. It checks the retained Active assignment, actual local health, and a fresh controller revalidation before draining. `PlannedDrainOutcome` includes either the owner receipt or the same dispatch for replay with the preserved exit; uncertain writes keep the fence quarantined. Neither result authorizes successor startup.
- `NativeReadinessObserver::claim_successor_launch` uses the separate execution mTLS credential. `NativeSuccessorLaunch` retains the checked owner dispatch and monotonic deadline, can revalidate without renewal, and can privately rehash its exact materialized image. It does not itself start the process or authorize workers or ingress.
- `NativeReadinessObserver::start_managed_successor` consumes that dispatch and
  starts the actual rehashed server in its paused update mode, under the
  shared local launch fence. Runtime configuration and the diagnostic port
  are explicit, not inherited from the agent. It checks the private,
  owner-bound PID receipt before transferring the independently held sole
  writer from the launch deadline to the caller's original, at most
  five-minute monotonic local hold. Recovery uses its signed launch bound.
  `ManagedSuccessorBoot::confirm_worker_admission` sends one already-authorized
  decision to that exact PID and requires its acknowledgement. It never retries
  an uncertain delivery or opens ingress. A partial frame, cancelled host
  acknowledgement or expired hold closes the sole writer even if the
  supervisor is awaiting IO. Only an acknowledged explicit EOF while live
  plus verified clean exit releases the fence; failure/expiry retains it.
  `ManagedSuccessorBoot::observe_readiness` can measure only after that
  acknowledgement and verifies the same owned listener before and after
  the bounded HTTP request. A ready response is evidence, not permission.
  `confirm_local_traffic` sends one separately authorized decision to that
  same listener. The reply acknowledges a temporary local app gate, not
  ongoing health, external ingress or an Active rollout.
  `supervise_ingress_bridge` uses a separate owner publication, verifies the
  owned listener and binds forwarding to the original non-renewable lease.
  Only a distinct IPv4 loopback entry is supported here. The agent checks
  both GET /health and GET /health/ready through that entry and records
  the evidence through the exact execution identity. It does not send an
  Active report or bind to a public interface. The guarded
  `confirm_serving_handoff` sends an independently granted lease to the
  same application PID once. `supervise_renewable_ingress_bridge` accepts
  an explicit serving key after the ingress receipt, verifies it over the
  execution mTLS connection and changes the existing listener's deadline
  and the writer's deadline only after the exact child acknowledges it
  within the incumbent window. It checks owner state and renews with fresh business and readiness measurements through that same
  listener. An expired, revoked, or otherwise unverified bridge closes
  without rebinding and withdraws the writer. Update can extend its window
  only on exact serving adoption or next-generation renewal. Recovery
  retains a separate finite diagnostic hold, not renewable serving.
  The stock opted-in orchestrator drives this handoff; public routing,
  Active promotion, escaped descendants and autonomous hard-stop during
  whole-runtime/host failure remain separate.
- `NativeCandidatePreflight` (Linux and Windows): A point-in-time result for the verified diagnostic child, returned only after cleanup and a final lease renewal. It is separate from serving readiness and never changes slot, worker, or owner state.
- `NodeWatchdog`: Active health monitor observing candidate execution windows and triggering recovery on failure.
- `WatchdogConfig`, `WatchdogStatus`, `WatchdogRecoveryReceipt`: Configuration and outcome receipts for watchdog monitoring.

## Configuration & Environment

The agent binary (`rustok-artifact-node-agent`) requires the following environment variables:
- `RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_ENDPOINT`: HTTPS endpoint (`https://...`) of the node controller.
- `RUSTOK_ARTIFACT_NODE_AGENT_SANDBOX_ENDPOINT`: HTTPS endpoint (`https://...`) of the sandbox worker daemon.
- `RUSTOK_ARTIFACT_NODE_AGENT_NODE_ID`: UUID uniquely identifying the physical or virtual host node.
- `RUSTOK_ARTIFACT_NODE_AGENT_ID`: Unique string identifier for the running agent instance.
- `RUSTOK_ARTIFACT_NODE_AGENT_STORAGE_CONFIG_JSON`: Valid JSON configuration for the CAS storage backend.
- `RUSTOK_ARTIFACT_NODE_AGENT_POLL_INTERVAL_MS`: Optional polling interval (default: 1,000 ms, min: 100 ms, max: 60,000 ms).
- `RUSTOK_ARTIFACT_NODE_AGENT_HEARTBEAT_INTERVAL_MS`: Optional lease heartbeat interval (default: 30,000 ms, min: 1,000 ms, bounded by assignment lease).
- Client mTLS variables: `RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_*` and `RUSTOK_ARTIFACT_NODE_AGENT_SANDBOX_*` for mutual TLS certificates and trust anchors.

## Minimum Contract Set

### Input DTOs/Commands
- `ModuleArtifactNodeAssignmentWorkItem`: Dispatched unit of work containing assignment specification, claim ID, database issue sample, persisted expiry, and reconciliation metadata.
- `ModuleArtifactNodeAssignmentReport`: Terminal or progress report submitted back to the controller.

### Domain Invariants
1. **Node Identity Pinning**: Agents reject assignments whose node, claimed agent, claim ID, expiry or expected observation revision disagree with the authenticated exact assignment.
2. **Local Lease Deadline**: Dynamic revision 2 subtracts full RPC latency from the bounded owner-clock window. New local steps and reports require a live monotonic lease; in-flight effects are not assumed cancelled.
3. **Zero-Attempt Pre-Switch Protection**: Candidate failures occurring during pre-staging or isolated boot consume 0 recovery attempts; predecessor serving capacity remains 100% untouched.
4. **Bounded Post-Switch Rollback**: Automated traffic or worker generation rollback consumes exactly 1 attempt; subsequent rollback requests fail closed.
5. **Fenced Worker Exclusivity**: Active worker generations must be fenced before candidate generation authorization, preventing duplicate job consumption.
6. **Masked Configuration Secrets**: Storage backend credentials and connection strings are redacted in `Debug` representations.

### Events / Outbox Side Effects
- Does not publish domain events directly; submits typed `ModuleArtifactNodeAssignmentReport` DTOs to the controller over mTLS gRPC.

### Errors / Failure Codes
- `ArtifactNodeAgentError`: `InvalidConfiguration`, `Controller`, `AssignmentIdentityMismatch`, `UnexpectedAssignmentPhase`, `Retryable`, `EvidenceEncoding`.
- `SlotSupervisorError`: `CandidateNotReady`, `PredecessorNotAvailable`, `InvalidTransition`.
- `ArtifactNodeMaterializationError`: `Retryable { detail }`, `Terminal { code, detail }`.

## Verification & Test Coverage

Verified via:
- Manifest standardization assertions in `src/contract_tests.rs`.
- Contract assertions covering `CRATE_API.md` required sections and debug implementations.
- Unit tests covering configuration parsing, interval limits, and HTTPS scheme enforcement.
- Unit tests covering CAS validation, payload media-type checks, and unsupported runtime rejection.
- End-to-end integration tests in `tests/slot_supervisor_and_watchdog_tests.rs`:
  - Full side-by-side rollout with health promotion.
  - Watchdog crash recovery with immutable receipt generation.
  - Pre-switch failure verification (0 recovery attempts consumed).
  - Post-switch recovery and single-attempt rollback limits.
  - Fenced worker generation handoff and symmetric rollback.
- `NativeReadinessObserver::probe_managed_first_install` claims only the
  expected Prepared first-install monolith for bounded launch observation.
  It starts the private, digest-verified image in `native-managed` mode, on
  IPv4 loopback with auto-migration off, and drains it before returning the
  actual response state. This method never reports Healthy or Active and
  refuses replacement assignments.
- Scoped verification: `cargo test -p rustok-artifact-node-agent`.
- Scoped linter: `cargo clippy -p rustok-artifact-node-agent --all-targets`.
- Gatekeeper verification: `python scripts/verify/verify-remediation-gate.py`.
