# Artifact node agent

## Native preparation mode

Set `RUSTOK_ARTIFACT_NODE_AGENT_MODE=native_preparation` on an independently
supervised agent instance. Use the existing controller HTTPS endpoint/mTLS
settings and `RUSTOK_ARTIFACT_NODE_AGENT_NODE_ID`; place the client certificate
in the controller's native allowlist. Set `RUSTOK_INSTANCE_ROOT` explicitly
to an initialized instance. No sandbox, object-store or DB configuration is
needed in this mode.

The owner supplies the role, release and exact digest and never leases a
ready-to-start or active assignment to this worker. For a new materialization,
the deployment provisioner must have placed the digest-addressed bytes in
`InstanceLayout::deployment_cache_entry`. The preparer does not fetch OCI
tags or supply a missing artifact. A retained exact role is rehashed before
reuse. Both paths enforce the publisher's shared two GiB limit. Each rollout
has its own preparation journal. The agent renews the
owner lease before materialization and while copying. It does not send an
observation after a failed renewal; already-copied immutable bytes may remain.
No outcome from this mode is process readiness or permission to switch traffic.

The local integration test uses the same disposable TLS fixtures documented
by [the node transport](../../rustok-artifact-node-transport/docs/README.md):

```sh
cargo test -p rustok-artifact-node-agent --lib -- --ignored --exact \
  native_preparer::tests::prepares_only_verified_bytes_and_never_writes_without_a_live_lease
```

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
