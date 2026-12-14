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
migrations, business traffic and workers. This startup check is not an
ongoing database lease or a production traffic cutover. A second cooperating
executor cannot start against that instance, even using
the same mTLS credentials. The retained process can produce a new, exact
`Healthy` report using the owner-issued claim. Release the local fence only
after confirmed clean drain. An unconfirmed exit or supervisor crash leaves
the fence in place for operator reconciliation; do not remove it without
proving the process and all its workers are stopped. The fence only protects
one trusted instance root and provides no cluster-wide worker or ingress
authority.

## Known Limitations / Pending Implementation

Neither the retained-process API nor its bounded diagnostic variant admits
traffic or issues `Active`. The standalone agent and stock installer aren't
wired to a durable serving supervisor. The real-process test uses the installer
schema ports on a fresh PostgreSQL database and observes `Healthy` while the child is alive and drains it without issuing
an installer completion receipt. The authority for serving admission,
ongoing supervision, and reconciliation on lost or aborted handoff still
needs to be wired before stock apply can finish. Replacement and recovery
launches remain outside this first-install capability.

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
is constrained to less than half the owner-issued assignment lease. An individual
heartbeat request has a timeout equal to that interval. On heartbeat error or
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
outages remain retryable and never produce false `healthy` or terminal
`failed` reports.

The agent does not provide a plaintext transport, in-process controller
fallback, tag resolution, OCI fallback, topology input, policy lookup,
capability broker, database access, sandbox execution of untrusted health
payloads, or application-server background task.

The `Native deployment on Windows` CI job runs the Windows snapshot and
listener tests on a native runner. It is separate from the Linux Core
PostgreSQL pilot and does not exercise the full Windows installer.
