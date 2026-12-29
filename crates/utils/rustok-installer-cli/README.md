# rustok-installer-cli

Public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

`rustok-installer-cli` is the selected `rustok-cli` provider for installer
operator commands. It owns terminal-adapter mapping only and delegates plan,
preflight and seed semantics to `rustok-installer`.

Preflight and apply use the `InstallerDeployment` supplied by trusted
composition. Fresh-bootstrap hosts can pass it to
`InstallerCommandProvider::with_deployment` without opening a database. The
provider owns preparation and rollout through the shared installer port.

## Installer input and refusal diagnostics

`install plan`, `install preflight` and `install apply --dry-run` share
strict normalized option validation. Unknown, missing-value and positional
arguments are rejected rather than silently converted to defaults. Supply
exactly one plaintext or secret-reference input for each credential.
Module enable/disable lists must contain distinct admitted owners and may
not disable Core; even plan refuses contradictory or unavailable selections.
The plan checks that the requested topology can use its signed receipt.
Preflight returns the shared redacted policy report with exit 1 on a
rejection; apply dry-run checks its execution options and preserves its
nonmutating preview exit code with an explicit `passed` boolean. A live apply
with a composed adapter retains the same report if its policy gate refuses
before opening the target. Unconfigured apply still fails closed before
target resolution. None of these previews attest to actual deployment.

A live executor failure returns exit 1 and a redacted structured report.
`installer_execution_refused` means the executor did not classify the
attempt as recovery-required; review preflight, secret availability and
trusted host preparation before retrying. `installer_recovery_required`
means effects may have crossed the recovery boundary: reconcile the exact
target, instance marker, session receipts and approved recovery evidence
before retrying. Neither result prints adapter error text or claims rollback.
The `requested_session_id` is the CLI-issued attempt correlation ID passed
to the shared executor, not evidence that a durable target session exists.
The `requires_recovery` and `next_action` fields are machine-readable.

## Inspect a signed backup target

Use the trusted target distribution's CLI and a separately provisioned
release receipt/public key, not a key or receipt from the backup. Supply
the target inventory SHA-256 from the reviewed restore request. Explicitly
select Outbox (Standard) or Iggy; the CLI verifies the actual compiled
inventory for that schema, not a user-supplied plan or database.

```sh
rustok-cli install inspect-backup-target \
  --event-delivery outbox \
  --target-inventory-sha256 <reviewed-target-inventory-sha256> \
  --base-distribution-receipt <signed-target-receipt.json> \
  --base-distribution-public-key <trusted-public-key-base64>
```

The existing Installer/Modules Ed25519 verifier checks the receipt and
validity window; the read-only adapter checks the linked host composition
and the signed `migration_plan_digest` against the canonical linked
inventory digest (SHA-256 of the export JSON including its final newline,
with `sha256:` prefix in the signed receipt). Opaque placeholder digests
cannot satisfy this check. The output is redacted target evidence with
both execution and serving authorization false. It does not verify current
revocation, source provenance, data contracts or the destination database;
does not launch anything; and must not serve as an admission receipt.
Existing release signer integration and owner authorization are follow-up
work. [Installer CLI run 51981334643](https://github.com/RusTokRs/RusTok/actions/runs/51981334643)
on `2616ef3b` passed sixteen exact test invocations, formatting and the
real stock Core CLI dispatch with an unusable database URL. Correct signed
canonical inventory succeeded, while wrong digest/layout/composition,
tampered/expired receipt and unsupported option were refused. No actual
database or cross-scope execution was admitted.

## Inspect the exact installer attempt

Select the intended target database through the existing local
`RUSTOK_DATABASE_URL` (or `DATABASE_URL`) runtime configuration and run
`rustok-cli install status --session-id <requested_session_id>`. This
read-only command looks up that exact non-nil UUID and its receipt metadata,
never another session. Without `--session-id`, status still reads the latest
session. Both projections omit the private plan snapshot, raw error,
lock-owner value, receipt diagnostics and installer version. An existing
record reports its typed state and evidence, not a new recovery decision.

A missing requested session returns exit 1, `installer_session_not_found`,
and `session_found: false` without inferring global initialization. A missing
latest session keeps its existing empty-success behavior. A failed provider
read returns exit 1 and unknown presence (`session_found: null`); the stock
runner's runtime startup failure exits 2 with a bounded reason. If the
session changes during evidence collection or stored status/receipt metadata
is invalid, the provider returns nonzero without publishing partial evidence.
Never infer cleanup or safe retry from these observations.

## Known Limitations / Pending Implementation

A process loss may prevent the apply report from being returned; automatic
resume, cleanup and cross-database reconciliation are not implemented by
these diagnostics. Session and receipt reads are separate observations;
they are not a transactional backup, proof of the target's physical identity
or permission to restore. Confirm the exact configured target independently.

## Core build

Build the normal platform CLI for the minimal Core composition with
`cargo build --locked -p rustok-cli --no-default-features`. It includes
Translation and the scoped installation schema, without the full owner's
CLI providers or schema features. Build the Core server with the corresponding
Core manifest and features. The CLI still checks the signature and exact
compiled composition of the supplied base bundle. Building without this
flag preserves the existing full CLI composition; it is not a substitute for
Core or Digital Case.

For the Digital Case CLI use
`cargo build --locked -p rustok-cli --no-default-features --features digital-case`.
Pair it with the server built from `modules.digital-case.toml`, including
Media, Accounting, Flex, Digital Keys and DigiSeller. Media commands are
registered under this profile; unrelated full-distribution providers are not.
The CLI validates the same signed base identity before installation. Signing a
composition does not force its modules on for every tenant.

## Stage a signed native update

`rustok-cli install update-stage --root /absolute/instance --database-secret-ref env:UPDATE_DB`
queues replacement preparation only. Provision
`RUSTOK_INSTALL_PREPARED_UPDATE_CONFIG` as a bounded absolute JSON file with
`controller_endpoint`, `preparation`, `recovery_backup` and `tools`. Set
the separate trusted key `RUSTOK_INSTALL_UPDATE_SUPERVISOR_PUBLIC_KEY`
from host provisioning, not from the signed approval. The installer controller uses the existing
`RUSTOK_INSTALL_CONTROLLER_*` mTLS credentials. The signed document,
expected current rollout, admitted candidate, instance marker, and measured
PostgreSQL primary must all match. The candidate image must already be in
the instance's digest-addressed deployment cache. The command neither
stops the current process nor runs migrations, seeds, or acknowledges
activation. Its receipt is a preparation receipt, not an update result.

Once the candidate is Prepared, run
`install update-drain-plan --root /absolute/instance --database-secret-ref env:UPDATE_DB --rollout-id <id>`
with the still-current preparation and host config to obtain the exact
plan digest and both artifact identities. This read cannot stop a process.

`install update-maintenance --root /absolute/instance --database-secret-ref env:UPDATE_DB`
registers a separate signed maintenance decision for that exact plan. The
host provisions an absolute `RUSTOK_INSTALL_UPDATE_MAINTENANCE_CONFIG` JSON
file with `controller_endpoint`, `maintenance`, `recovery_backup`,
`rollback_rehearsal` and `tools`. Provision the independent
`RUSTOK_INSTALL_MAINTENANCE_SUPERVISOR_PUBLIC_KEY` and
`RUSTOK_INSTALL_ROLLBACK_REHEARSAL_PUBLIC_KEY` as different keys.
The maintenance payload signs `rollback_rehearsal_digest`, the SHA-256 of the
canonical rehearsal payload. The `rustok.core_update_rollback_rehearsal`
receipt binds the exact rollout plan, both image digests, the installation
database, a distinct PostgreSQL database restored from that same backup,
the expanded journal, a read/write evidence digest, and its bounded validity.
Only a successful rehearsal valid through the requested maintenance window
can authorize a stop; old approvals without this evidence are refused by
the new CLI. Replace old CLI binaries before relying on the gate; it does
not revoke already recorded maintenance decisions.
The installer verifies these attestations. It does not restore, migrate or
launch a rehearsal database on its own. The existing opt-in
supervisor uses its distinct drain-only certificate to pick up a live
decision. The command receipt is not evidence of a clean exit. An expired,
unclaimed decision cannot be dispatched; reconcile rather than reissuing
the same rollout's stop decision.

For a retained release that the Modules owner has already prepared as a
Recovery, use `install recovery-drain-plan` with `--root`,
`--database-secret-ref`, and `--rollout-id`. The absolute
`RUSTOK_INSTALL_RECOVERY_DRAIN_CONFIG` JSON file contains
`controller_endpoint`, `tools`, `recovery_backup` and an `inspection`
object with `node_id`, `placement`, `target`, `operations_release_id`,
`candidate_artifact_digest` and `recovery_backup_digest`. The read-only
plan includes the exact incumbent PID and the plan digest.

Use `install recovery-maintenance` with `--root` and
`--database-secret-ref`. Provision `RUSTOK_INSTALL_RECOVERY_MAINTENANCE_CONFIG`
with the same keys as update maintenance, but sign a
`rustok.core_recovery_maintenance` decision against the Recovery plan.
The separate `rustok.core_recovery_target_rehearsal` receipt must name the
retained candidate in `tested_artifact_digest` and attest to reads and
writes by that artifact on an isolated database restored from the exact
backup, with automatic migrations disabled. Hash the copied journal as
the canonical JSON array of `[version, applied_at]` pairs sorted
bytewise by version. Recovery compares this digest to the live journal
before recording the decision. Provision separate trust keys
`RUSTOK_INSTALL_RECOVERY_SUPERVISOR_PUBLIC_KEY` and
`RUSTOK_INSTALL_RECOVERY_REHEARSAL_PUBLIC_KEY`. Update evidence is not
accepted. These commands do not stage a Recovery, dispatch the stop,
launch a process, restore a database or switch traffic.

Once the exact clean exit is recorded,
`install update-launch-plan --root /absolute/instance --database-secret-ref env:UPDATE_DB --rollout-id <id>`
reads a launch plan, including the exit evidence digest, for the independent
launch signer. This uses the same still-current preparation trust as the
drain plan and cannot start a process.

`install update-launch --root /absolute/instance --database-secret-ref env:UPDATE_DB`
registers a separately signed `rustok.core_update_launch` decision. Provision
an absolute `RUSTOK_INSTALL_UPDATE_LAUNCH_CONFIG` JSON file containing
`controller_endpoint`, `launch_file`, `schema_evidence`, `recovery_evidence`
and `tools`. Its separate trust anchor is
`RUSTOK_INSTALL_LAUNCH_SUPERVISOR_PUBLIC_KEY`. The two evidence files must
hash to their respective digests in the signed document. The command prints
only the bounded JSON handoff: publish it atomically to the opted-in
supervisor's local handoff path. Registering a launch does not acknowledge
boot, admit workers or mark the replacement Active.

`install update-worker-plan --root /absolute/instance --database-secret-ref env:UPDATE_DB --rollout-id <id>`
returns the current durable boot receipt, worker plan digest and launch
deadline for the worker signer. It uses the still-current preparation
configuration and returns no plan until the exact successor has booted.

`install update-workers --root /absolute/instance --database-secret-ref env:UPDATE_DB`
records one `rustok.core_update_workers` decision for that PID. Provision an
absolute `RUSTOK_INSTALL_UPDATE_WORKERS_CONFIG` JSON file with
`controller_endpoint`, the signed `workers` object, `recovery_evidence` and
`tools`. Set the independent
`RUSTOK_INSTALL_WORKERS_SUPERVISOR_PUBLIC_KEY`. Sign the returned `boot`
and `worker_plan_digest` in the worker payload alongside the operator,
placement, measured PostgreSQL identity and operations-tool release.
Time the decision to be valid for at most 30 seconds without outliving
the confirmed launch decision. Atomically deliver the JSON result to the
supervisor's separate `worker_handoff_file`. A successful command records
authorization, not consumption, readiness, ingress, or Active.

`install update-traffic-plan` and `install update-traffic` require the same
explicit `--root` and `--database-secret-ref`. The absolute JSON file named
by `RUSTOK_INSTALL_UPDATE_TRAFFIC_CONFIG` provisions `controller_endpoint`,
`placement`, `target`, `tools`, `observation_file` and `traffic_file`. The
first command reads the agent's exact readiness observation and prints
the owner plan without writing a grant. An independent signer signs
`rustok.core_update_traffic` with that observation and plan digest; the
second command verifies the signature using
`RUSTOK_INSTALL_TRAFFIC_SUPERVISOR_PUBLIC_KEY`. Degraded readiness requires
explicit signed `allow_degraded`. This is a machine-timed exchange: send a
decision lasting at most ten seconds, within twenty seconds of the measurement
and before the launch authority expires. Atomically deliver the output to
the configured agent traffic handoff path. This is private loopback only,
not published ingress, a serving lease, or an Active rollout.

`install update-ingress-plan` and `install update-ingress` use an explicit
`--root` and `--database-secret-ref`. Provision an absolute
`RUSTOK_INSTALL_UPDATE_INGRESS_CONFIG` JSON file with `controller_endpoint`,
`placement`, `target`, `tools`, `request_file` and `ingress_file`.
The request comes from the exact running node after local traffic has been
consumed. The first command reads the owner plan; the independent signer
binds that plan and request in `rustok.core_update_ingress`. The second
command verifies `RUSTOK_INSTALL_INGRESS_SUPERVISOR_PUBLIC_KEY` separately
from the traffic key and returns a short-lived publication handoff as JSON.
Automate this exchange inside the original local traffic window. The
command neither binds a port nor extends that window, and does not mark
the rollout Active.

`install update-serving-plan` and `install update-serving` use explicit
`--root` and `--database-secret-ref`. The absolute JSON file
`RUSTOK_INSTALL_UPDATE_SERVING_CONFIG` provisions `controller_endpoint`,
`placement`, `target`, `tools`, `node_id`, `receipt_file` and
`serving_file`. The optional read-only plan resolves the executor and
listener from the acknowledged ingress receipt. A machine signer can
sign that receipt and node directly in `rustok.core_update_serving`; the
authorizing command resolves and verifies the exact live plan again. Set
`RUSTOK_INSTALL_SERVING_SUPERVISOR_PUBLIC_KEY` independently of the ingress
key. Issue and deliver the lease handoff immediately: the owner requires
a measurement within three seconds and a still-live original publication.
The signed horizon is at most five minutes, but individual generations
last at most five seconds. These commands do not mark the rollout Active.

`install update-activate-plan` and `install update-activate` also require
explicit `--root` and `--database-secret-ref`. The absolute
`RUSTOK_INSTALL_UPDATE_ACTIVATION_CONFIG` JSON provisions
`controller_endpoint`, `placement`, `target`, `tools`, `node_id`,
`rollout_id`, `lease_key` and `activation_file`. Take the rollout and
lease identities from the serving handoff. The read-only command returns
the exact node, artifact, lease generation and observation digest after
the compatible successor acknowledges the original handoff and renews.

Use a separate signer pinned by
`RUSTOK_INSTALL_ACTIVATION_SUPERVISOR_PUBLIC_KEY` for
`rustok.core_update_activation`. Set an expiry no later than the current
lease expiry and set `allow_degraded` explicitly. The approval is valid
for at most five seconds; the owner also requires an observation no
older than three seconds. Automate the plan, signature and submission:
if renewal overtakes the signed generation, obtain and approve a new
plan rather than reusing the old proof. The command returns the owner
activation receipt; it does not start a new process or renew the lease.
This step is not called automatically by `install apply`. Apply Modules
migrations 000334 and 000335 before using these versions on an existing
target.

The stock activation boundary can be tested separately on a disposable
loopback PostgreSQL cluster. Use the Content server and matching
Content CLI by default, with the independent artifact node controller.
The exact Content preparation can be checked without linking via
`--plan-only --verify-content-boundary`. The scope excludes e-commerce and
Digital Key owner schemas, while Digital Case retains Digital Key. A database
created using an older broader Content/Core inventory is deliberately not
rebound to the narrower journal; use a newly provisioned disposable database
or a separate approved transfer plan for persistent data.
Reuse the already-linked pair rather than building every release profile.
Set `RUSTOK_NATIVE_SUCCESSOR_BOOT_TEST_BINARY`
to the server. To test a different build, explicitly set
`RUSTOK_NATIVE_SUCCESSOR_TEST_MODULES_MANIFEST` to its matching TOML; the
incompatible version-migration scenario defaults to Digital Case. The
fixture resolves one canonical manifest path for baseline, predecessor,
successor and Recovery. Set `RUSTOK_NATIVE_STOCK_ACTIVATION_FIXTURE` to a temporary
directory containing `rustok-cli`, `rustok-artifact-node-controller`,
`ca.crt`, `server.crt` (SAN `localhost`), `server.key`,
`allowed.crt`, `allowed.key` and the client's DER SHA-256 fingerprint
(`sha256:<hex>`) in `allowed.sha256`. Use test certificates only. With
`RUSTOK_MODULES_TEST_DATABASE_URL` pointing to the disposable cluster:

```sh
# Once per revision, if the exact scoped test artifact is not already available:
cargo test --locked -p rustok-modules --no-default-features --lib --no-run
# Run the reported rustok_modules test executable, not another server build:
/absolute/path/to/rustok_modules-test-executable \
  distribution_rollout::tests::postgres_native_drain_requires_an_exact_maintenance_decision \
  --ignored --exact
```

This mode runs the real CLI, mTLS installer identity controller, database
event writer and managed successor against one live serving lease. It does
not exercise the stock agent or the earlier signed update commands.

To test the earlier launch boundary instead, build the ignored subprocess
test with `cargo test -p rustok-artifact-node-agent --bin rustok-artifact-node-agent --no-run`
and set `RUSTOK_NATIVE_STOCK_PAUSED_AGENT_TEST` to that test executable.
Add a distinct `executor.crt`, `executor.key` and `executor.sha256` to the same
temporary TLS fixture. The same PostgreSQL test then runs stock
`install update-launch`, the actual controller launch RPC, and the node
agent's production successor supervisor. It supplies owner-fixture
preparation and a recorded predecessor stop, and checks that the exact
successor starts paused and shuts down cleanly without a worker or HTTP
grant. It neither restarts a missing supervisor in production nor tests a
real predecessor stop or update migration.

Set `RUSTOK_NATIVE_STOCK_AGENT_CUTOVER=1` with that subprocess to keep
the same agent and successor running from `update-launch` through
`update-workers`, `update-traffic`, `update-ingress`, `update-serving` and
`update-activate`. The fixture uses separate test signing keys, checks
backend diagnostics before business admission, verifies that ingress
stays closed before its approval, and requires a new serving generation
on the same PID and port after activation. The predecessor stop and
schema/recovery evidence are still fixture inputs. These commands are
not a single `install apply` run.

To additionally verify a real predecessor exit, set
`RUSTOK_NATIVE_STOCK_PREDECESSOR_BINARY` to a compatible artifact of the selected profile
with a different digest and `RUSTOK_NATIVE_STOCK_TEST_PG_DUMP` to the test
cluster's `pg_dump`. Add a third peer `drainer.crt`, `drainer.key` and
`drainer.sha256`. This starts a real managed predecessor, calls
`update-maintenance` against its live assignment with a fresh test backup,
and requires the agent's clean-exit receipt for that exact PID before
launching the successor. The fixture restores the archive only into a
separate rehearsal database, uses fixture release/admission state, and
does not test the first-install supervisor's in-process handoff.

Set `RUSTOK_NATIVE_STOCK_VERSION_MIGRATION=1` only with the complete cutover
fixture and two builds whose migration inventories differ by exactly one
migration. The older build must not contain Channel migration
`m20261214_000023_bind_legacy_shop_routes_to_default_channel`; the newer
build must contain it. Alternatively set the variable to the exact added
migration identity for another independently linked pair. This mode creates
an account through the predecessor API, restores a test copy from that
database's backup, and runs the new migration only on the copy. It verifies
that every original journal row and timestamp survives and exactly the
named row is added. The exact predecessor refuses that expanded journal
at the managed host's typed `schema_readiness` startup stage, without
exposing the underlying database error or opening a listener.
The separately signed negative rehearsal must be rejected by
`update-maintenance` before any stop authorization, while the old listening
process continues to read existing accounts and accept new writes. Both
owner heads and the original journal remain unchanged. This is a negative
compatibility check, not a rollback command. Never remove migration history
to make the old executable start. For local fixture builds, a deliberately
added migration must be confined to a disposable source/build variant and
never registered in the production inventory.

Without the version-migration flag, use two compatible artifacts with the
same inventory. The same fixture signs a positive rehearsal only after the
predecessor reads the original account, creates another on the copy and
reads it back via the API. The Recovery CLI scenario also signs an otherwise
exact negative rehearsal and requires refusal before permitting a separate
compatible approval. A positive signature bound to a different journal
must also be refused by the live owner. Neither refusal may change the
owner heads or live journal or stop the incumbent from serving. The maintenance grant can then trigger the real
exit, followed by the separate launch and optional activation steps.
With agent cutover enabled, the fixture creates another account through the
active successor and stops it through the supervisor. It then starts the
retained artifact on the same test database with automatic migrations
disabled, requires the same serving readiness (`ok` or `degraded`) as
before the update, and verifies reads of both accounts and a new write. The migration journal and owner release
pointers must stay unchanged. This restart is test-only; it does not issue
a rollback command, publish ingress or change the active release.

With `RUSTOK_NATIVE_STOCK_RECOVERY_CLI=1`, the compatible full agent-cutover
fixture also tests the new CLI commands against the still-serving successor.
Use a current server and controller that support serving continuity through
Recovery preparation. The fixture restores a fresh post-update backup in
a separate test database, rehearses the retained artifact, signs the exact
CLI plan, and verifies that the correct decision records one undispatched
grant while an attestation testing the wrong artifact is refused. It
does not execute the stop through the Recovery grant.

Set `RUSTOK_NATIVE_STOCK_RECOVERY_OWNER_DISPATCH=1` in that same fixture to
also exercise the internal owner port. It requires the exact current serving
executor and PID and checks that issuing the bounded Recovery dispatch leaves
the incumbent serving. It invokes the internal owner port, not the separate
execution-only mTLS Recovery claim.

Instead, set `RUSTOK_NATIVE_STOCK_RECOVERY_EXECUTE=1` (without the owner
dispatch flag) with a current controller and agent test binary to exercise
the real stop. The local successor's ingress config opts in through a fresh
absolute `recovery_exit_file` and renewable serving handoff. The agent
revalidates the granted stop, withdraws loopback ingress, waits for its exact
child to exit cleanly, and writes the one-use local record. The fixture
verifies the PID, artifact and dispatch key and does not move owner rollout
heads. The agent writes the local record first, then obtains a durable exit
receipt from a controller that supports `RecordRecoveryDrain`; if the owner
acknowledgement is missing or invalid, the node retains its fence. The
receipt is not permission to launch the retained binary. The separate
`install recovery-launch-plan` command uses the existing read-only Recovery
inspection config and an explicit rollout ID to resolve the retained image
and confirmed exit. `install recovery-launch` reads the launch document and
evidence paths from `RUSTOK_INSTALL_RECOVERY_LAUNCH_CONFIG` (same fields as the
Update launch config), using the independent key in
`RUSTOK_INSTALL_RECOVERY_LAUNCH_SUPERVISOR_PUBLIC_KEY`. The signed contract is
`rustok.core_recovery_launch`, not `rustok.core_update_launch`. This records
the paused-launch decision only. It cannot dispatch, start workers, or open
traffic; the Update launch transport does not consume it.
Set `RUSTOK_NATIVE_STOCK_RECOVERY_LAUNCH_CLI=1` with the complete Recovery
execution fixture to exercise this separate signed launch decision and its
exact replay. Without this flag, the physical test ends the managed Recovery
path after the durable exit and only checks the test-only compatible restart.

The separately opted-in node mode `native_recovery_boot` reads a bounded
absolute JSON file named by `RUSTOK_ARTIFACT_NODE_AGENT_RECOVERY_BOOT_CONFIG`.
Provision `handoff_file`, `signed_evidence_file`, `stopped_receipt_file`,
`boot_receipt_file`, `operations_release_id`, `loopback_port`, and explicit
`environment` for the staged retained image. The trusted key comes from
`RUSTOK_ARTIFACT_NODE_AGENT_RECOVERY_LAUNCH_PUBLIC_KEY`. Obtain the exact stop
receipt identity from the Recovery launch plan, including its drain dispatch
key; the mTLS owner response must match it. The node uses the Recovery-only
claim and a server supporting `native-managed-recovery`. This server checks
its own image and confirms its PID against the owner before initializing any
workers or binding a listener. Older executables without that server mode
cannot take part in managed Recovery. Do not use a normal serving entry point
to bypass the check.
For the stock fixture, build the real agent executable with
`cargo build --locked -p rustok-artifact-node-agent --bin rustok-artifact-node-agent`
and set `RUSTOK_NATIVE_STOCK_RECOVERY_BOOT_AGENT` to its absolute path. The
earlier subprocess test executable is not a replacement for this binary.

While that process is paused, `install recovery-worker-plan` uses the same
read-only config and explicit rollout ID to obtain the confirmed boot
receipt, worker plan digest and remaining launch window.
`install recovery-workers` verifies the independently signed
`rustok.core_recovery_workers` document for that receipt and plan, the
installed target, and the provisioned artifact, backup and controller tools.
Use `RUSTOK_INSTALL_RECOVERY_WORKERS_CONFIG` (same fields as the Update
workers config) and `RUSTOK_INSTALL_RECOVERY_WORKERS_SUPERVISOR_PUBLIC_KEY`.
The signed approval lasts at most 30 seconds and cannot outlive the launch
approval. An exact retry does not extend it. Update worker commands do not
accept this grant. The CLI response records authorization, not readiness or
traffic publication.

To opt in to worker startup, configure both `worker_handoff_file` and
`readiness_file` in `native_recovery_boot`. Both must be distinct fresh
absolute paths with an existing parent. After observing the boot receipt,
deliver the CLI response atomically at `worker_handoff_file` before the
worker grant expires. The agent sends it only to its retained PID using a
Recovery-specific private frame. The host consumes the matching owner grant
once, revalidates the signed launch and database, and starts with migrations
off. The agent measures the exact loopback listener and writes one redacted
diagnostic observation to `readiness_file`. Only `GET /health/ready` and
`GET /health/live` are open until the separate traffic handoff described
below. Ingress is not admitted. The process is drained on shutdown or by the end of
its original launch window. The retained binary must support the Recovery
worker frame as well as Recovery boot.

The browser-smoke configuration deliberately disables Email. Its
`email_backend` and `module:email` checks are therefore `Degraded`, even
without Recovery. Do not treat that as a cutover-ready result. For an
end-to-end `Ok` check, run the stock Recovery worker fixture with
`RUSTOK_NATIVE_STOCK_RECOVERY_WORKERS=1` and provide both
`RUSTOK_NATIVE_STOCK_RECOVERY_SMTP_PORT` and
`RUSTOK_NATIVE_STOCK_RECOVERY_SMTP_CA` (an absolute CA file from the
disposable TLS relay in `scripts/verify/verify-digital-keys-pilot.py`).
Only the Recovery child uses that SMTP configuration. The fixture expects
`Ok` after the live probe and checks that the actual GraphQL and login routes
still return HTTP 503.

`install recovery-traffic-plan` inspects the fresh `Ok` observation for the
exact retained PID, port and consumed worker grant. `install recovery-traffic`
records an independently signed, at-most-ten-second loopback decision under
`rustok.core_recovery_traffic`. Use the same fields as the Update traffic
config, but provision `RUSTOK_INSTALL_RECOVERY_TRAFFIC_CONFIG` and
`RUSTOK_INSTALL_RECOVERY_TRAFFIC_SUPERVISOR_PUBLIC_KEY` independently.
`allow_degraded` must be false. Update cannot inspect or consume this grant;
an exact retry cannot renew it. Authorization alone opens no routes,
publishes no ingress, and changes no observed release.

To exercise the exact process, configure a distinct fresh absolute
`traffic_handoff_file` alongside the worker and readiness files in
`native_recovery_boot`. Deliver the response from `install recovery-traffic`
atomically at that path. The agent sends the matching observation's grant
only to its retained child using a Recovery-specific frame. The host
consumes it once and opens business requests only on its existing loopback
listener. It closes those routes for new requests at its monotonic deadline
or on owner validation loss, leaving diagnostics available until the
launch window closes. No Update frame, serving renewal or ingress admission
is supported on the Recovery pipe.

`install recovery-ingress-plan` resolves a distinct loopback ingress port
against the exact, already-consumed Recovery traffic decision and its live
PostgreSQL deadline. Use `RUSTOK_INSTALL_RECOVERY_INGRESS_CONFIG` (same fields
as Update ingress). `install recovery-ingress` records a separate
`rustok.core_recovery_ingress` signature under
`RUSTOK_INSTALL_RECOVERY_INGRESS_SUPERVISOR_PUBLIC_KEY`. The grant cannot
outlive its parent, and an exact retry does not issue a new key or extend
its deadline. The Update dispatcher cannot claim it. To exercise the
bridge on a disposable target, configure `ingress` in the Recovery boot
agent with `port`, `request_file`, `handoff_file`, and `receipt_file`.
Read the exact request published by the agent and deliver the CLI result
atomically to the fresh handoff path. The listener is loopback-only and
cannot renew or change release state. Use `RUSTOK_NATIVE_STOCK_RECOVERY_INGRESS=1` together with the local
Recovery traffic fixture. Enable `RUSTOK_NATIVE_STOCK_RECOVERY_BRIDGE=1`
for a real agent bridge; add `RUSTOK_NATIVE_STOCK_RECOVERY_BRIDGE_DROP_CONTROLLER=1`
to verify withdrawal before expiry on connection loss. That branch expects
the Recovery agent to stop without clearing its local launch fence; it must
not start the test-only normal-serving restart around that retained fence.

Use `install recovery-cutover-plan` on a fresh observation from that
bridge. Independently sign a `rustok.core_recovery_cutover` intent over
the returned `plan_digest`, node, operator, placement, target, tools
release and deadline. `install recovery-cutover-check` verifies the intent
under `RUSTOK_INSTALL_RECOVERY_CUTOVER_PUBLIC_KEY` against the same live
owner plan. Both commands use `RUSTOK_INSTALL_RECOVERY_CUTOVER_CONFIG`
with `controller_endpoint`, `placement`, `target`, `tools`, `node_id`,
`receipt_file` and `cutover_file`. Neither command switches traffic or
creates a serving lease. The proof can expire before the temporary
ingress itself.
Set `RUSTOK_NATIVE_STOCK_RECOVERY_CUTOVER=1` with the live Recovery bridge
fixture to run the signed preflight and check refusal after expiry. This is
not a permanent Recovery activation or release transition.

For renewable Recovery, configure the optional fresh absolute
`ingress.serving_handoff_file` in the Recovery agent. Run
`install recovery-serving-plan`, independently sign
`rustok.core_recovery_serving` binding the exact ingress receipt and
`expected_cutover_plan_digest`, then run `install recovery-serving`.
These use `RUSTOK_INSTALL_RECOVERY_SERVING_CONFIG` (controller endpoint,
placement, target, tools, node ID, receipt file and serving file) and
`RUSTOK_INSTALL_RECOVERY_SERVING_SUPERVISOR_PUBLIC_KEY`. Deliver the exact
handoff atomically to the agent. Only the retained host can acknowledge
continuity; only its execution mTLS identity can renew. A separate
`install recovery-activate-plan` reads the renewed generation. Independently
sign `rustok.core_recovery_activation` and run `install recovery-activate`
using `RUSTOK_INSTALL_RECOVERY_ACTIVATION_CONFIG` (controller endpoint,
placement, target, tools, node ID, rollout ID, lease key, activation file)
and `RUSTOK_INSTALL_RECOVERY_ACTIVATION_SUPERVISOR_PUBLIC_KEY`.
No degraded override is valid in Recovery. A serving grant alone does not
reselect the retained release. Both stages require a live owner and the
exact signed deployment target. The stock opt-in physical fixture is
`RUSTOK_NATIVE_STOCK_RECOVERY_SERVING_CUTOVER=1` with the Recovery bridge.

Set `RUSTOK_NATIVE_STOCK_RECOVERY_TRAFFIC=1` alongside the healthy SMTP
worker fixture to exercise this stage. On the 826-entry Content journal,
the stock CLI refused a stale or degraded sample, a cross-channel Update
approval, and the degraded override. The exact grant was durably recorded
and replayed without extending its window. GraphQL returned 503, and the
journal and observed rollout were unchanged. Also set
`RUSTOK_NATIVE_STOCK_RECOVERY_LOCAL_TRAFFIC=1` with a retained binary that
supports the Recovery traffic frame to exercise local consumption, real
account access, expiry, and rejected replay.

## Commands

Every `install plan`, `install preflight`, and `install apply` invocation
requires an explicit `--root <path>`. Relative paths resolve against the
invocation directory; all local runtime paths are derived from that root.
Use `--event-delivery outbox` (default) or `--event-delivery iggy` to select
installation intent. Iggy requires PostgreSQL and an existing pre-admitted
journal target; `--create-database` is incompatible. Build the CLI with
`--features iggy-schema` to opt in to that migration plan. Host preflight
reports the unsupported schema if that capability is absent. Dry-run validates the
choice but cannot prove database admission. Apply checks the actual migration
inventory and writer, and does not automatically provision Iggy. The
distribution rollout availability gate remains in force.

- `rustok-cli install plan` renders a validated, redacted plan without DB access.
- `rustok-cli install preflight` evaluates installer policy without mutation.
  A rejected report remains visible in the output and exits with code 1.
- `rustok-cli install apply` runs the typed plan through the same installer
  state machine used by HTTP, including database readiness, schema, seed,
  admin provisioning, verification, and durable receipts.
- `rustok-cli install status [--session-id <uuid>]` reads exact (or latest)
  durable session and redacted receipt metadata through
  `rustok-installer-persistence` on the configured runtime database.
- `rustok-cli seed apply` applies the typed seed workflow through owner-owned
  database writers. Optionally pass `--starter <name>` (e.g. `--starter default`)
  to immediately import a starter content blueprint into the provisioned tenant.
- `rustok-cli starter import` imports a declarative blueprint pack into an existing
  tenant. Accepts `--starter <name>` (built-in blueprint such as `default`) or
  `--file <path>` (custom JSON blueprint), with `--dry-run` to validate without mutation.
  Blueprint writes use the active Events publisher for the target database.
  See the [Starter Blueprints & Demo Data Guide](../../../docs/guides/starter-blueprints.md) for architectural details.

`install apply --dry-run` and `starter import --dry-run` validate and render preflight
evidence without mutating the target database.

Distributed plan, preflight, and apply additionally require a platform-signed
base-distribution receipt and its Ed25519 public key through
`--base-distribution-receipt` plus `--base-distribution-public-key`, or the
matching `RUSTOK_INSTALL_BASE_DISTRIBUTION_*` environment variables. The CLI
verifies the bounded regular file, signer-key digest, validity interval, exact
bundle identity, and executable-composition match before producing a plan.
The receipt is supply authority for a fresh target, not caller-selected module
metadata; its owner-ledger import and distributed rollout remain fail-closed
until their canonical adapters are connected.


## Opt-in pre-provisioned Core

The default remains fail-closed. For an independently prepared first install,
the host may set `RUSTOK_INSTALL_PREPARED_CORE_CONFIG` to an absolute,
protected JSON file. It contains:

- `controller_endpoint`: the provisioned HTTPS controller origin;
- `supervisor_public_key` and `preparation`: the independent Ed25519 trust
  key and signed `CoreInstallPreparation` record from provisioning;
- `files`: absolute paths for `monolith` and `recovery_backup`;
- `tools`: the separately signed operations release, its trust key, and
  absolute package/controller/reconciler/agent paths;
- `rollout_timeout_secs`: a positive deadline of at most 300 seconds.

Set the dedicated installer mTLS variables under `RUSTOK_INSTALL_CONTROLLER`:
`_CLIENT_CERT_PEM`, `_CLIENT_KEY_PEM`, `_SERVER_CA_PEM`, and
`_SERVER_DOMAIN`. Provisioning must already have supplied the independently
verified exact artifact, reserved a clean primary PostgreSQL database, and
restore-tested the retained backup. The verified source may be outside the
instance cache. After the shared executor prepares the exact signed instance
layout, target confirmation publishes the exact bytes using the canonical
native cache publisher; an already verified cache entry is reused. A conflicting
entry is never overwritten, and missing or changed bytes before rollout stop
the attempt. No role or serving authority is granted by staging. Sign the exact
normalized plan and topology, the existing numeric
TCP endpoint and catalog identities, and the staged and recovery digests.
Use authorized credentials that can read `pg_control_system()` on this
target. Do not use `--create-database`, certificate reuse, or an ambient
connection shortcut. Plan discovery still works without this configuration.

Apply checks preparation before mutation and rechecks the actual target
before the first migration. A successful submission creates only the
desired Modules rollout. The independently managed executor must still
bring the monolith to health and convergence; without it, apply reports
recovery required rather than success. Do not replace or retry an outstanding
owner operation by signing new evidence under the same rollout identity.


The clean Linux stock-apply pilot uses this pre-provisioned path with a
real controller and independent loopback supervisor. It confirms that the
command returns a deployment receipt and that the exact Core keeps serving
after the CLI exits. This is not confirmation of a public or multi-node
deployment, Windows, update, or rollback. Digital Case passed the same
stock path separately, with its own exact signed composition and live
18-module catalog.

### Observe the linked backup composition offline

On the actual source distribution (while it remains available) and the
intended target distribution, explicitly select the installation event
delivery profile. No application database, tenant, server, or signing key
is required:

```sh
rustok-cli install observe-backup-composition --event-delivery outbox > composition-observation.out
```

The diagnostic returns the linked composition revision/hash, exact complete
native registry (slug, observed version, always-on classification including
modules without migrations), canonical migration export, both byte hashes,
and the explicitly accounted shared-schema owners. It refuses an invalid
profile, an unavailable compiled schema, missing roster or unexplained
migration contributors. The archive tool accepts both exact JSON strings
in its existing evidence file formats. For example, in an existing empty
private evidence directory, extract the strings without re-serializing them:

```sh
python3 - <<'PY'
import hashlib, json
from pathlib import Path
raw = Path("composition-observation.out").read_text()
report = json.loads(raw.split("\n", 1)[1])
for name, field, checksum in (
    ("module-registry.json", "module_registry_json", "module_registry_sha256"),
    ("migration-plan.json", "migration_plan_json", "target_inventory_sha256"),
):
    data = report[field].encode("utf-8")
    assert hashlib.sha256(data).hexdigest() == report[checksum]
    with Path(name).open("xb") as output:
        output.write(data)
PY
```

The registry page snapshot identifies the exact offline compiled membership,
not tenant lifecycle or an authorized live registry query. The identical
registry bytes digest is independently recomputed by the signed target
inspection below. The migration plan uses the same owner byte export as
`export-migration-plan`; do not reformat it before binding local migration
sources. Use the reviewed manifest and separately bound
`migration-source-report.json` for the real archive and full history
candidate. This observation does not assert installed data, source/build
provenance, current release authorization, or permission to restore.
The [local Standard source binder](../../../xtask/README.md#bind-one-observed-standard-backup-composition)
runs this observer on a selected freshly built CLI and attaches checked
Git source evidence, without claiming a signed or historical build attestation.
All authority flags are false.

### Bind a reviewed archive history to the signed target

To join the offline history candidate to the selected signed release in the
same read-only operation, append all four options to `inspect-backup-target`:

```sh
rustok-cli install inspect-backup-target \
  --event-delivery outbox --target-inventory-sha256 <inventory-sha256> \
  --base-distribution-receipt <signed-target-receipt.json> \
  --base-distribution-public-key <trusted-public-key-base64> \
  --history-candidate history-candidate.json \
  --archive-sha256 <selected-archive-sha256> \
  --target-manifest-sha256 <selected-manifest-sha256> \
  --acknowledge <candidate-acknowledgement-sha256>
```

The candidate from `rustok-backup-archive preview-restored-history` includes
the complete observed target registry (slug, version, always-on
classification), including modules with no migrations. The CLI compares it
with the actual registry bound by the signed host composition, then checks
the exact history and canonical migration inventory against that same signed
receipt. A named exclusion cannot mask a registered module; a migration
contributor not accounted for in the selected membership is refused with
its name. All four history options are required together. Output binds the
existing signed release evidence and the exact candidate review with all
authority flags false. A candidate explicitly prepared for changed Standard
scope goes through the same signed target check and the migration owner's
read-only scope planner. Both installation declarations are re-derived,
the retained original and deferred fresh-only markers are reported, and
only the exact pending data steps are planned. Ordinary restore execution
still refuses changed binding; Standard/Iggy conversion is unsupported.

The raw target manifest SHA-256 is a separately selected byte identity, not
the signed host composition hash. The candidate checksum is not a signature;
this check does not authenticate archive origin, prove target source/build
provenance independently, verify current operator policy, or grant import,
migration or serving authority. Use the actual isolated receipt afterward.
Core intentionally includes the shared Flex schema without standalone Flex
registration. The canonical migration export explicitly declares this
schema-only contributor, bound by the signed target inventory digest. The
actual review compares its exact distinct roster; a registered module
cannot be hidden as schema-only and an unexplained contributor or named
schema exclusion fails.

[Installer CLI 52251676752](https://github.com/RusTokRs/RusTok/actions/runs/52251676752) on `f5edd6a` passed all 16 exact invocations, including the actual linked Core signed history review with Flex schema-only, contradictory roster and named exclusion refusal, stock base inspection/status dispatch against disposable PostgreSQL, and scoped formatting. The combined review was exercised by the linked owner test, not a standalone stock combined-command invocation.
[Roundtrip 52251676681](https://github.com/RusTokRs/RusTok/actions/runs/52251676681) on `f5edd6a` passed all 38 exact targeted invocations and scoped formatting. The historical schema-only fixture verified fresh isolated import and two forward steps, preserved original rows, journal timestamps and object hash, and refused unexplained or forged contributors before database creation. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52251676681/artifacts/18031924272).

[Installer CLI 52307134350](https://github.com/RusTokRs/RusTok/actions/runs/52307134350) on `34c0707` passed all 16 exact targeted invocations, including the separately signed actual linked Core review against a synthetic predecessor marker and an actual pending migration, exact old/deferred markers, rehashed contradiction refusal, stock base inspection/status and scoped formatting. This does not establish stock-to-stock captured source or standalone combined-command execution.

[Installer CLI 52372034585](https://github.com/RusTokRs/RusTok/actions/runs/52372034585) on `27c25a3` passed all 16 exact targeted invocations and scoped formatting, including actual linked Core offline observation, deterministic exact registry/plan bytes and hashes, real archive reader and migration-name preview, signed target parity, empty registry and unsupported-option refusal, explicit-target descriptor, and stock signed base CLI dispatch. The observed journal is a fixture, not a physical stock capture; standalone observer and combined-command subprocess evidence remain separate.
