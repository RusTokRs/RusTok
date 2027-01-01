# Artifact node agent

## Native preparation mode

Set `RUSTOK_ARTIFACT_NODE_AGENT_MODE=native_preparation` on an independently
supervised agent instance. Use the existing controller HTTPS endpoint/mTLS
settings and `RUSTOK_ARTIFACT_NODE_AGENT_NODE_ID`; place the client certificate
in the controller's native allowlist with `preparation` scope (the default).
Set `RUSTOK_INSTANCE_ROOT` explicitly
to an initialized instance. No sandbox, object-store or DB configuration is
needed in this mode.

The owner supplies the role, release and exact digest and never leases a
ready-to-start or active assignment to this worker. For a new materialization,
the deployment provisioner must have placed the digest-addressed bytes in
`InstanceLayout::deployment_cache_entry`. The preparer does not fetch OCI
tags or supply a missing artifact. A retained exact role is rehashed before
reuse. Both paths enforce the publisher's shared two GiB limit. Each rollout
has its own preparation journal. The agent renews the owner lease before and
during materialization and again before reporting. It derives a conservative
monotonic deadline from the owner's remaining window, including RPC latency,
and rejects stale, mismatched or unusable receipts. It does not send an
observation after a failed renewal; already-copied immutable bytes may remain.
No outcome from this mode is process readiness or permission to switch traffic.

The local integration test uses the same disposable TLS fixtures documented
by [the node transport](../../rustok-artifact-node-transport/docs/README.md):

```sh
cargo test -p rustok-artifact-node-agent --lib -- --ignored --exact \
  native_preparer::tests::prepares_only_verified_bytes_and_never_writes_without_a_live_lease
```

## Native offline startup probe

Set `RUSTOK_ARTIFACT_NODE_AGENT_MODE=native_startup_probe` on Linux or Windows to add a
process check to the same preparation flow. Use the same controller and
instance settings. Enable it before preparing a rollout: assignments already
marked `prepared` are not leased to this worker again.

The agent copies and rehashes the admitted role binary in a private temporary
directory under the instance work directory. Keep the work directory under
the operations account's control and inaccessible to candidate service
accounts. The agent runs only the binary's `native-startup-probe` command
with a fresh challenge and an empty environment. This server command reads
its compiled composition, answers on the child's stdout pipe, and exits
without opening the application database or binding a serving listener.

Success still reports only `prepared`. An invalid reply, nonzero exit, or
timeout cannot produce a successful preparation report, and the agent checks
the owner lease again before reporting. This is not application readiness or
permission to switch traffic.

## Native candidate preflight

On Linux and Windows the outside supervisor can use
`NativeReadinessObserver::run_candidate_preflight` with a Prepared monolith
assignment, an exact verified private copy, an explicit loopback port, and a
restricted environment map. Supply `RUSTOK_ENV`, absolute
`RUSTOK_CONFIG_DIR` and `RUSTOK_JWT_KEYRING_FILE`, and a PostgreSQL
`DATABASE_URL` restricted to the diagnostic reads. JWT issuer, audience,
MAC root and expiry overrides are optional; other entries, including process
loader, bind, and auto-migration flags, are rejected. No ambient environment
is passed; auto-migration is forced off. On Windows the process receives a
`SystemRoot` obtained directly from Win32, not from the caller's map.

The supervisor renews the mTLS lease before spawning, verifies the exact
listener around `/health/candidate`, and reaps the diagnostic child before
returning. The exchange is bounded and requires another owner renewal for
either diagnostic result. Neither `Passed` nor `Unavailable` changes a
local slot or writes an owner report. The port is not a serving target.
A separate serving child is still required for `/health/ready` and any
subsequent transition.

## Native serving readiness observation

On Linux and Windows, the trusted executor can use `NativeReadinessObserver` with its
owner-issued Prepared monolith claim, private verified artifact copy, retained
child handle and dedicated IPv4 loopback port. It renews the assignment lease
before and after the request. It checks that the retained child is running
the verified file in the same network namespace and owns the unique listener
before and after reading public `/health/ready`. The request uses no proxy,
redirect, connection reuse or credentials. Configure the public endpoint to
return the aggregate status only; the observer rejects expanded responses.

The platform implementation is fail-closed: Linux uses the executable,
network namespace and listener inode from `/proc`. Windows uses the child
process image's volume/file identity and the
[IP Helper IPv4/IPv6 listener tables](https://learn.microsoft.com/en-us/windows/win32/api/iphlpapi/nf-iphlpapi-getextendedtcptable)
to reject a foreign PID, wildcard or competing listener. Windows exposes
the owning PID here, not a Linux socket inode. The Core host also sets
`SO_EXCLUSIVEADDRUSE` before binding on Windows. The common layer retains
the child handle and repeats verification around the request.
The Windows snapshot requires a volume with persistent ACLs, uses a
protected owner/SYSTEM directory, and holds the executable open against
writes and deletion until cleanup.
The supervisor must keep the deployment root and private listener under its
own control. A `degraded` response is never mapped to `ok`.

For the first install only, `start_managed_first_install` retains the verified
monolith, its private control pipe and its exclusive local launch fence.
The trusted supervisor supplies an absolute, regular `RUSTOK_MODULES_MANIFEST`
for that exact serving composition. No implicit monorepo default is used.
Provisioning also passes the signed `RUSTOK_CORE_INSTALL_PREPARATION_FILE`
and the independently configured `RUSTOK_CORE_INSTALL_SUPERVISOR_PUBLIC_KEY`.
The agent supplies the release and node from the assignment. Host startup
validates the signature, executable, prepared instance and the actual
PostgreSQL endpoint, cluster identifier and database OID before application
migrations, business traffic and workers. A signed first install waits on the
private pipe for worker admission before application startup. Once the
application is ready, only the loopback readiness/liveness routes are exposed
until the traffic command. The bounded acceptance method sends that command
under a fresh Healthy assignment while Modules is Activating, verifies the
same child actually opens a non-diagnostic HTTP route, then drains it. EOF
closes ingress and begins normal shutdown; out-of-order bytes are rejected.
An unsigned generic managed process still accepts EOF only. Use a matching
signed Core and operations tool release; there is no fallback protocol.
This is not an ongoing database lease or an external cutover. A second cooperating
executor cannot start against that instance, even using
the same mTLS credentials. The retained process can produce a new, exact
`Healthy` report using the owner-issued claim. Release the local fence only
after confirmed clean drain. An unconfirmed exit or supervisor crash leaves
the fence in place for operator reconciliation; do not remove it without
proving the process and all its workers are stopped. The fence only protects
one trusted instance root and provides no cluster-wide worker or ingress
authority.

## Supervised local first install

On Linux or Windows, set `RUSTOK_ARTIFACT_NODE_AGENT_MODE=native_first_install`
on the independently managed operations service, not the installer process.
Use a signed operations tool release, an initialized instance root, the same
controller mTLS settings and a node certificate with native execution scope.
Set `RUSTOK_ARTIFACT_NODE_AGENT_FIRST_INSTALL_CONFIG` to an absolute regular JSON
file protected by the operations account (it may contain the database URL).
It contains distinct nonzero `child_port` and `ingress_port` fields and an
`environment` map with the explicit Core configuration listed above. Expect
the signed role bytes in the existing deployment cache. Start the service
before submitting the first-install rollout; it waits for preparation for up
to five minutes and refuses replacement/recovery serving.

This mode owns a real IPv4 loopback ingress listener; it cannot expose a
public or fleet route. It checks the exact child owns the private listener
before and after each upstream connect, and verifies readiness and ordinary
HTTP through the ingress before reporting `Active`. The still-running
supervisor claims and renews the converged assignment, periodically checks
readiness, and withdraws ingress on health or lease loss. The listener and
each forwarded connection have a bounded owner-clock-derived monotonic
deadline even on first install. Every accepted heartbeat updates the live
window, and a repeated owner expiry cannot extend it. The Healthy-to-Active
claim and first heartbeat finish within the previous window and preserve
the exact deployment, assignment, agent and next observation identity.
There is no unbounded first-install ingress or reopening after expiry.
If the supervisor is awaiting an RPC, separately scheduled ingress
tasks close at the previous deadline. A distinct task also owns the sole
first-install control writer before the W worker admission. Accepted
heartbeats publish the same conservative deadline throughout the Prepared
health observation, exact Prepared-to-Healthy handoff and Active
supervision. The incumbent Prepared budget is retained instead of inferred
from the stale original assignment. Cancellation or expiry during a
control write closes the pipe without replaying a partial admission.
The host's existing EOF protocol immediately closes its admission gate
and requests ordinary worker shutdown, without needing another supervisor
poll. The stock Update and Recovery worker-control sequences use the same
independent writer. Closing its sole stdin (including explicit EOF, expiry
or cancelled admission) starts a separate bounded 15-second grace timer.
If the child owner has not settled the process when it expires, the timer
signals the exact retained process group on Linux or duplicated direct
process handle on Windows, even while the supervisor awaits IO. It retries
signaling for at most another three seconds, but does not reap or report
exit. A synchronous guard serializes force intent, final nonblocking reap,
and handle abandonment. Even a zero-status leader cannot acquire clean
evidence after force intent. Only the owner can certify the observed exit;
there is no guarantee during whole-runtime/host freeze or of external
effect quiescence. All stock Linux native launches (offline, diagnostic,
first-install, Update and Recovery) additionally install
`PR_SET_PDEATHSIG(SIGKILL)` before exec via the shared command builder.
The pre-exec hook checks the original parent PID after setting the signal,
so a role cannot execute after reparenting before installation. If either
check fails, launch fails closed. Linux delivers this signal upon death of
the spawning thread, including abrupt agent death without an EOF watchdog
or Rust Drop. A normal role exit remains possible while the parent lives.
The setting is not inherited by forked descendants and can be cleared by
privileged exec or credential changes; trusted stock roles must not do so
or explicitly clear it. This direct-role fail-stop is neither kernel
process-tree containment nor a clean exit receipt.
The shared managed launch fence latches the attempt before OS spawn.
Tokio's high-level process spawn could start a standard child but return
an error while adapting pipes or registering its reaper. Stock native
launches instead retain the original standard child and establish the
exact signal guard before converting stdin/stdout individually. Partial
pipe registration failure triggers bounded forced settlement; confirmed
forced exit and unconfirmed cleanup remain distinct failures. Cancellation
and guard-initialization failure request an exact stop and transfer any
unreaped handle to a dedicated reaper started before OS creation. It polls
without blocking the runtime, never signals after guard detachment, and
does not certify clean drain. A child whose exit cannot be established
remains uncertain. Preserve the durable file even for an apparently early
spawn failure and prohibit another spawn with the same fence. Deliberate
reconciliation must establish quiescence before releasing it. The public
borrowed-child path retains its caller-owned Tokio spawn contract.
On intentional shutdown it closes ingress, obtains a live explicit EOF
acknowledgement, drains the exact child, and records the stopped assignment
under the retained lease. Ingress withdrawal is terminal: the listener is
closed, all admitted forwarding tasks are joined, and an unsuccessful or
cancelled close cannot be used to release a launch fence. The stop dispatch
is checked again after closing ingress and inside the sole writer task
immediately before acknowledged EOF. Watchdog/cancelled EOF never
authorizes a planned stop receipt or fence release. Failure cleanup joins
the writer with a bounded wait, allows ordinary host shutdown, and retains
the fence even if the resulting process exit is successful. On a
normal error path or drain timeout the supervisor attempts bounded
termination and waits for the owned child handle. Linux stock launches
use a dedicated process group, retain the leader without reaping during
status checks, and inspect group members before accepting the leader's
successful exit. Executing residual members invalidate clean drain and
trigger bounded forced group cleanup; if it cannot be confirmed, the fence
remains quarantined. A previously reaped leader cannot authorize numeric
PGID signaling or certify group cleanup. Public Linux borrowed drain requires
its caller to create the dedicated group. Windows retains direct-child
termination; there is no Windows tree guarantee in this slice. Before a
successful drain, a previously exited successor or missing control pipe is
rejected. Offline startup probes retain the child outside the lease-watched
future and explicitly reap it on lease loss. Drop requests Linux group
termination before releasing the leader handle, but it cannot wait.
Trusted roles must not escape the group, change UID to evade proc visibility,
or run an independent reaper. This is bounded group observation, not an
atomic kernel cgroup membership proof. The Linux direct-role parent-death
signal is not evidence of group quiescence after abrupt agent/host death.
Escaped descendants and externally committed operations require separate
host evidence. A controller outage or ambiguous exit can leave the owner
state requiring reconciliation. Do not automatically restart this
first-install mode or clear a quarantined lock. Use a separate deliberate
recovery operation.

## Known Limitations / Pending Implementation

This service is an explicit local-only deployment path. It is not public
ingress, HA worker fencing or replacement/recovery supervision. The complete
production service registration still needs packaging. The first-install JSON
may explicitly opt in with `"maintenance_drain": true` (default false). Supply
the drain-only client credentials under
`RUSTOK_ARTIFACT_NODE_AGENT_DRAIN_CONTROLLER`, with the same TLS field suffixes
as the normal controller configuration. It uses the same controller endpoint
but must not reuse the execution certificate.

While its existing child serves, the opt-in supervisor keeps polling the
preparation-only port for the next image. It separately polls for an already
approved, time-bounded owner decision for its exact running predecessor. One dispatch key may be replayed within the original
15-second maximum, without extending the window. It rechecks the assignment,
actual local health and controller authorization before removing ingress.
A missing, expired or unavailable dispatch leaves the process serving under its
normal lease. A clean planned stop is reported using the same dispatch key,
not as a failure observation. An unacknowledged write retains its evidence and
quarantines the fence. A spent or expired dispatch is not reassigned; use
explicit reconciliation rather than restarting the handoff automatically.

The stock installer still has no production host authority for creating the
maintenance decision; prepared bytes alone cannot cause downtime. Successor
worker and traffic admission are separate and not implemented by this hook.
The agent library can claim the separately authorized successor through its
execution connection and rehash the exact materialized monolith under the
bounded dispatch. It checks the retained stop receipt and signed evidence
digest, and revalidation cannot extend the deadline. The supervisor API can
start the verified executable in paused `native-managed-update` mode under
the same launch fence. The PID receipt proves signed PostgreSQL/owner boot,
not HTTP readiness. Its guard can send one separately authorized worker
decision to that PID over the private pipe; the reply confirms consumption,
not startup. The application can then report live and ready on the explicit
loopback port. The opt-in supervisor can now deliver the separately
authorized worker decision and verify diagnostic readiness. It does not
orchestrate traffic, ingress or the Active transition.

On Linux, the ignored agent test
`planned_stop_records_the_real_exit_without_failure_and_quarantines_uncertain_write`
runs an actual child and loopback ingress through the gRPC adapter. Provide
a disposable `RUSTOK_NATIVE_AGENT_TEST_TLS_DIR` with a test CA/server and
separate `executor.*` and `allowed.*` client identities including fingerprints.
It exercises an acknowledged drain and an unavailable response with exact retry,
against a test-only Modules port. No installed server, database or production
credential is used by this test.

The disposable
Linux pilot can run the real agent binary via
`RUSTOK_NATIVE_FIRST_INSTALL_AGENT_BINARY` alongside the regular managed
lease fixture; without it the bounded probe never reports `Active`.
To also exercise pre-provisioned `rustok-cli install apply`, provide the
Core CLI in `RUSTOK_STOCK_INSTALL_CLI_BINARY`, the real controller in
`RUSTOK_PREPARED_CORE_TEST_CONTROLLER`, and a separate installer TLS
identity (`allowed.crt`, `allowed.key`, `allowed.sha256`) in the fixture
directory. The managed executor uses its own `executor.*` identity. Stock
apply must populate an initially empty, digest-addressed instance cache;
the independent agent materializes the installer-produced bytes and only
then reports Active. The runner requires explicit cache/materialization
evidence in addition to the matching durable deployment receipt. The
pilot creates and tears down a disposable PostgreSQL cluster; both database
administration and the installed Core use the isolated IPv4 loopback TCP
endpoint with the fixture's SCRAM credential. Unix sockets are disabled;
ambient libpq settings and database URIs are not accepted. The pilot
also provisions a physically separate PostgreSQL control cluster for the
mandatory Backup module and initializes the real owner ledger. Managed first
install and successor/recovery allow exactly the complete four-variable
Backup control binding (`RUSTOK_BACKUP_CONTROL_DATABASE_URL`, database name,
system identifier, database OID). The non-serving candidate receives none
of those credentials; no backup worker/vault/restore authority is admitted.
An absent control binding still degrades the Backup owner, and the native
supervisor does not promote a degraded Core to Healthy or Active.
For a stock-only Digital Case run, select the Digital Case CLI and server,
then use `--digital-case-install-binary` with `--managed-lease-test` and
`--native-tls-fixture`. That mode does not rebuild the demo or simulate
commerce.

The Linux disposable-PostgreSQL integration test
`native_preparer::tests::exact_serving_core_is_observed_only_under_the_matching_live_lease`
uses the native TLS fixtures, a built Core binary at
`RUSTOK_NATIVE_STARTUP_PROBE_TEST_BINARY`, and a private JSON environment map
at `RUSTOK_NATIVE_SERVING_TEST_ENV_FILE`. Use only the disposable PostgreSQL,
JWT and loopback configuration from the
[Core pilot harness](../../../../scripts/verify/verify-digital-keys-pilot.py).
Do not point the test at a deployed instance or reuse its credentials.
The installer-persistence test
`postgres_native_health_handoff_records_healthy_without_active` also requires
`RUSTOK_NATIVE_AGENT_TEST_TLS_DIR` (including the execution certificate) to
exercise the positive report against the real owner with a verified test
HTTP child. It leaves the rollout at Activating, without an installer receipt.

## Paused successor handoff

For the existing `native_first_install` supervisor, explicitly enable
`maintenance_drain` and provision its distinct drain credential. The
optional `successor` object in the same config takes `handoff_file`,
`signed_evidence_file`, `operations_release_id`, `loopback_port` and
`environment` (the dedicated successor runtime allowlist). Set
`RUSTOK_ARTIFACT_NODE_AGENT_LAUNCH_PUBLIC_KEY` independently. Use absolute
paths and atomically publish the JSON returned by `install update-launch`
only after the old exit has been acknowledged. The saved file is a hint:
it must match the exact clean receipt retained by this running supervisor,
both signed evidence hashes, the node and the tool release. Only the
execution mTLS identity can claim the separately authorized launch.

The supervisor waits up to five minutes after the confirmed exit for a usable
handoff and owner dispatch. A missing, stale or mismatched handoff does not
launch a process. A valid handoff permits one boot attempt under the
existing exclusive fence;
uncertain boot does not allow another attempt. This mode retains the exact
paused child for up to five minutes from before process creation, until
shutdown or failure. The sole writer task initially expires at the earlier
launch or hold deadline. Only an exact boot receipt obtained within that
window transfers the writer to the original local hold, not a new owner
permission.
Without `worker_handoff_file`, it never sends worker admission. With that
optional distinct absolute path, publish the JSON from `install update-workers`
atomically for this boot. The agent rejects expired or mismatched delivery
before sending one worker frame. The server still verifies and consumes the
durable one-use decision. After the exact acknowledgement the supervisor
probes `/health/ready` for up to 30 seconds within the same five-minute hold,
checking that the same PID owns the exact loopback listener. The writer
independently expires at the hold deadline, even while awaiting a signer or
owner RPC. A partial frame or cancelled/mismatched host acknowledgement
withdraws it immediately. Expiry or uncertain admission requests ordinary
shutdown and retains the fence; only an explicit live EOF acknowledgement
and verified clean exit may release it. There is
no business admission without a separate traffic handoff, no Active
report, and no automatic crash/restart resumption.

The optional `traffic` object requires `worker_handoff_file` and two fresh,
separate absolute paths: `observation_file` and `handoff_file`. Use a
trusted local directory on a filesystem supporting hard links; publication
is atomic and refuses to overwrite an existing observation. The signer's
runner reads this one observation, and delivers the separately authorized
`install update-traffic` output atomically to the second path. The agent
rejects substitution of the sample, port or PID and sends at most one V
frame after the worker acknowledgement. The Update hold narrows to the
accepted traffic window. During the exact window it verifies
`/health` and `/health/ready` directly on the same owned listener. Use a private
backend port without a reverse proxy; the supervisor rejects reusing the
predecessor's ingress port. Without a separate ingress publication or
serving transition the supervisor drains on expiry; providing only the
diagnostic observation never admits traffic.

The optional `successor.ingress` configuration requires `traffic` and a
distinct nonzero `port` on IPv4 loopback, different from the backend and
the predecessor's ingress. Keep it outside public reverse-proxy routing.
Provision separate absolute `request_file`, `handoff_file` and
`receipt_file` in a trusted local directory. The request is written
without replacement after V is acknowledged and both direct probes pass.
Atomically deliver the output of `install update-ingress` to the handoff
path. The agent claims the exact publication over execution mTLS before
binding, verifies both health routes through the bridge, and writes the
owner-acknowledged measurement receipt without replacement. That receipt
is evidence only. Expiry, withdrawal, lost authority or failed measurement
closes the port and existing connections. The sole writer shares the
accepted temporary ingress deadline in Update, so worker shutdown does not
wait on supervisor IO. Unless separately configured for renewal, the stock
path stops at the temporary publication. Recovery retains only its bounded
diagnostic hold after a temporary traffic/ingress subwindow ends; it cannot
adopt a renewable serving lease. Neither
mode marks the rollout Active.

## Successor serving lease

Set the optional absolute `successor.ingress.serving_handoff_file`
distinct from the other exchange files to keep the same IPv4 loopback
listener after temporary publication. A signer must read the original
ingress receipt, independently call `install update-serving` with its
signed decision and atomically deliver the JSON handoff while both the
receipt and publication are still live. By default no renewable handoff
is read. The same execution mTLS principal reads that grant, and the existing child
must acknowledge the exact handoff over its private pipe before the
listener and control writer deadlines change. Both remain bounded by
the incumbent window until Q acknowledgement. Reads of the same generation
never extend either window.
Only a successful next-generation renewal based on fresh `/health` and
`/health/ready` measurements through the same bridge can extend it. Failure
to confirm current authority or meet the deadline closes the listener and
its connections and withdraws the worker/traffic writer. A planned Recovery
stop of this Update incumbent first joins ingress, then obtains explicit
EOF acknowledgement within both the serving and original stop budgets;
watchdog EOF cannot authorize its receipt. Production signer provisioning, public routing and
the `Active` transition remain separate.

The Linux test `successor_bridge_retains_listener_and_withdraws_on_serving_lease_loss`
uses a verified local test child, a test-owned Modules port and disposable
execution mTLS credentials in `RUSTOK_NATIVE_AGENT_TEST_TLS_DIR`. It needs
no real database or instance credentials.

## Dynamic sandbox mode

`rustok-artifact-node-agent` is an independently supervised operations-tool
process outside application role bundles. It requires an already prepared
`RUSTOK_INSTANCE_ROOT`; it never claims or initializes a filesystem root.

## Required configuration

- `RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_ENDPOINT` — HTTPS endpoint for the
  artifact-node controller.
- `RUSTOK_ARTIFACT_NODE_AGENT_SANDBOX_ENDPOINT` — HTTPS endpoint for the
  isolated Rhai sandbox worker.
- `RUSTOK_ARTIFACT_NODE_AGENT_NODE_ID` — non-nil UUID bound by the
  controller's verified mTLS certificate identity map.
- `RUSTOK_ARTIFACT_NODE_AGENT_ID` — exact non-empty agent identifier bound by
  the same map.
- `RUSTOK_ARTIFACT_NODE_AGENT_STORAGE_CONFIG_JSON` — one `StorageConfig` JSON
  object for the shared durable artifact CAS. Local storage is rebound to the
  instance root's canonical `storage` directory; S3-compatible configuration
  may use workload credentials rather than embedding credentials in JSON.

The optional `RUSTOK_ARTIFACT_NODE_AGENT_POLL_INTERVAL_MS` is bounded from 100
to 60,000 milliseconds and defaults to 1,000 milliseconds. The optional
`RUSTOK_ARTIFACT_NODE_AGENT_HEARTBEAT_INTERVAL_MS` defaults to 30 seconds and
is constrained to less than half the owner-issued assignment lease. Dynamic
protocol revision 2 requires the final database issue sample and persisted
expiry in claim/replay and heartbeat replies. The agent derives a monotonic
deadline from the positive remaining window (at most the owner TTL) minus
the full measured RPC round trip and clock precision margin. It validates
exact claim identity and rejects regressed or expired renewals. A replay of
the same expiry cannot extend the local deadline. Heartbeats wake at the
earlier of the configured interval or half the remaining local window, and
each request is bounded by both its interval and the current deadline.
No new materialization, monitoring retry or report starts after local
expiry or heartbeat loss. Drain revision 1 agents and upgrade controller
and agents together; mixed dynamic revisions fail closed. On heartbeat error or
timeout the agent waits for the in-flight materializer future before returning
without starting a report; a report already dispatched is awaited. A stuck
materializer or report can therefore stall that agent iteration indefinitely and
needs operator investigation. This is not a durable execution fence:
materialization may continue, shutdown or process termination may interrupt the
wait, and already-issued effects need separate reconciliation.

Controller mTLS client material uses the
`RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER` prefix:

- `CLIENT_CERT_PEM`
- `CLIENT_KEY_PEM`
- `SERVER_CA_PEM`
- `SERVER_DOMAIN`

Rhai sandbox mTLS client material uses the separate
`RUSTOK_ARTIFACT_NODE_AGENT_SANDBOX` prefix with the same suffixes. A
controller credential is never reused as sandbox-worker authority by default.

## Materialization and readiness

For every claimed assignment the agent reads the exact owner-issued physical
CAS generation, if present, and verifies its SHA-256 digest. The locator is a
UUID, not a caller-controlled storage path; a missing generation object never
falls back to a digest path or another generation. Legacy claims explicitly
omit the generation. The agent echoes the generation in its report and health
evidence; it has no database access or active-generation discovery. It then
atomically materializes the verified bytes at
`<instance-root>/cache/module-runtime/payload/sha256/<shard>/<digest>`. Existing
files are rehashed. Corrupt regular files are replaced from CAS; links,
junctions, and other unsafe filesystem entries fail closed.

The agent validates Rhai source or workspace bytes without executing guest code
and verifies the remote isolated Rhai worker's authenticated readiness before
reporting `healthy`. It compiles an exact Wasmtime Component locally without
instantiating or executing the guest before reporting `healthy`. Local prepared
markers are keyed by the runtime fingerprint and payload digest, and are never
treated as owner convergence evidence by themselves.

Static-promotion and sidecar assignments are reported as terminal failures:
the former belongs to the distinct static distribution aggregate and the latter
has no implemented dynamic runtime. CAS, filesystem, and sandbox transport
outages during forward preparation stay retryable without inventing a
terminal or healthy report. Healthy/Active monitoring repeats the exact
runtime check; one retryable error is retried after one second under the
live claim, and a second unavailable observation reports `failed` with
`health_observation_unavailable`. This reports inability to establish
readiness, not a physically terminated runtime. The owner alone maintains
the existing Healthy/Active phase on successful Healthy refresh. The agent
checks report receipts against the sent observation. Monitoring iterations
yield for at least five seconds (or the configured poll interval if larger);
forward preparation continues immediately. A process/worker that stops
reporting still requires an explicit freshness/execution-fence policy.

The agent does not provide a plaintext transport, in-process controller
fallback, tag resolution, OCI fallback, topology input, policy lookup,
capability broker, database access, sandbox execution of untrusted health
payloads, or application-server background task.

The `Native deployment on Windows` CI job runs the Windows snapshot and
listener tests on a native runner. It is separate from the Linux Core
PostgreSQL pilot and does not exercise the full Windows installer.
