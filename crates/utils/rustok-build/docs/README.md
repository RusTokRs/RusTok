# rustok-build documentation

The build capability owns queued build persistence, immutable execution-plan
contracts, command construction, and read-only build projections. It owns no
production release, publisher, deployment, activation, or rollback contract.

`BuildRuntimeMode` and `RoleBuildPlan` carry the selected host lifecycle with
the immutable execution plan. The server manifest composer is the adapter that
selects role-specific embedded surfaces; deployment backends forward the mode
as `RUSTOK_RUNTIME_HOST_MODE` rather than inferring it from artifact names.
`BuildRequest::artifact_identity` keeps selected distribution composition in
the same idempotency boundary as the manifest, profile, and runtime mode.

`BuildService` is the read owner for active build state and bounded build
history pages. Host transports supply only a validated
page request. `rustok-build` maps persistence state to the framework-neutral
`PlatformBuildSnapshot`; transports do not import the underlying SeaORM entity
or reconstruct status/profile codes.

New build creation returns the inserted model, including the saved reason and
execution metadata, so immediate projections and newly created composition
receipts use the same data as persistence. Existing immutable receipts are not
rewritten; a historical replay can still contain an incomplete older result,
and operators should consult the build read surface for current state.

Native candidate enqueue takes the serving composition fence first. In
PostgreSQL the existing owner transaction uses READ COMMITTED and takes a
transaction-scoped advisory lock for the canonical candidate request hash
before looking up or inserting the build. The hash includes the serving base
revision and manifest hash, target manifest hash, deployment profile, and
execution plan. SQLite uses its existing composition writer reservation.
Separate operator receipts can therefore point at one queued, running, or
completed candidate. Failed or cancelled work does not prevent a new attempt.
Existing duplicate records are not rewritten or cancelled. This rule does not
grant deployment authority and does not change non-candidate build admission.

The transport boundary is the read-only `BuildControl`, shared as
`SharedBuildControl`. GraphQL and native admin adapters consume the same active
build and history snapshots.

`BuildExecutionService` dry-runs render the selected queued plan without
claiming the build, changing persistence, publishing lifecycle events, writing a
manifest, or starting a process. The preview is a read snapshot, not a lease:
another executor can claim or change the build immediately afterward. Running
and terminal builds remain ineligible for preview.

For errors observed by a live executor after a claim, including plan preparation
and manifest materialization, the executor attempts to record a failed build.
If start-event publication fails immediately after a claim, the claim path also
attempts to record failure before returning the delivery error. Failure-recording
or failure-event errors are reported alongside the original error. Persisted and
broadcast executor-failure messages are generic; the caller receives the original
error chain. A committed terminal status is not overwritten by these failure attempts, and a status
update that observes a final or concurrently changed status fails rather than
silently continuing. Publication is still post-commit: an error can describe a
notification failure after a success or failure was already recorded.

Local Cargo/Trunk commands retain the shared `rustok-runtime` exact child
owner, with noninteractive stdin, inherited stdout/stderr and a single
monotonic two-hour deadline per command (matching the static worker's maximum
command budget). On timeout or observation failure the owner attempts bounded
forced settlement; cancellation drops the owner and requests forced stop and
independent reap. Neither path counts as success. Linux checks the original
cooperative process group before accepting leader exit; other Unix and
Windows observe the direct leader, not the whole process tree.

The existing workspace OS lock spans the entire queued pipeline. A nonempty
`target/.rustok-build-execution.lock` is now also an unresolved launch marker:
it is persisted before spawn and cleared only after timely ordinary success,
a proven start failure, or an observed ordinary nonzero exit with Linux group
settlement. A timeout, signal, interrupted setup, cancellation or unconfirmed
stop retains it; the next cooperating invocation refuses that workspace even
if the OS lock has been released. A standalone command uses the same lock.
For recovery, stop other local executors, reconcile the original processes
(including descendants), database status and shared output files, and only
then truncate the existing lock file to zero while holding its exclusive lock.
Do not unlink the inode, run cargo clean or delete the target directory as a
way to bypass the marker. Older executors must be stopped before adopting this
contract. This is a cooperative local fence; unrelated tools, target directory
replacement, escaped descendants, filesystem loss or machine failure are not
contained by it.

These measures are not durable database crash recovery or global build
admission. Task cancellation, process loss, a hung or failed database/publisher,
or failed failure recording can still leave a running build. Same-status CAS
is not a lease or an ordered progress version. Notifications are not an atomic
durable outbox and may be lost, repeated or reordered. Operators must reconcile
actual side effects before recovery. The targeted PostgreSQL terminal-transition
contention test and execution prerequisites are listed in the
[implementation plan](./implementation-plan.md).

## Release-Safety Boundary

Under the accepted
[module release rollback safety decision](../../../../DECISIONS/2026-08-06-module-release-rollback-safety.md).
`rustok-modules` is the sole operator-level owner of
static release selection, predecessor eligibility, recovery, desired/observed
rollout, and incident outcome. `rustok-build` remains the immutable role-build
plan/validation owner and shared non-operator build foundation.
`rustok-static-distribution-worker` is the sole static role-bundle
executor/publisher and returns one canonical digest-bound receipt.
`rustok-build` retains neither a second static publisher nor an independent
public active-release head or rollback command. There is no dual-write or
fallback path. See the [implementation plan](./implementation-plan.md).
