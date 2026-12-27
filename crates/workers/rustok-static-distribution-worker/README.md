# rustok-static-distribution-worker

## Purpose

`rustok-static-distribution-worker` is the separately deployed trusted CI
executor boundary for reviewed native module promotions.

## Responsibilities

- Expose the current `rustok.static_distribution` mTLS service.
- Validate the complete owner-claimed immutable distribution work item.
- Require deployment-pinned launcher, job configuration, toolchain, and target
  identities.
- Stage an idempotent bounded job bundle containing deterministic generated
  composition output.
- Share the strict digest-addressed source archive parser from
  `rustok-build-source` with the untrusted module-build worker.
- Invoke only fixed programs with cleared environments, original monotonic deadlines, and the shared Linux native child owner.
- Admit each launcher attempt once; accept or replay its exact receipt only after observed successful launcher settlement.
- Accept only a terminal receipt bound to the exact claim, composition, input,
  generated output, launcher, job configuration, toolchain, and target.
- Parse one strict digest-pinned job configuration and validate the fixed CAS,
  Cargo, Rustc, publisher, publisher configuration, toolchain, target, and
  resource identities during worker readiness.
- Materialize the platform and every promoted source, verify each promoted
  Cargo package/version/lock, and apply generated dependencies, registry source,
  and composition manifest only inside the isolated workspace.
- Regenerate the final workspace lock offline, run only the fixed locked test
  and release-build commands, and bind the resolved lock digest to evidence.
- Invoke only the digest-pinned evidence publisher and accept its receipt only
  when it binds the exact publisher request and all required evidence digests.
- Publish the fixed native executable plus CycloneDX SBOM, SLSA provenance,
  and test-evidence OCI referrers, then sign the exact artifact digest through
  the shared KMS-only Cosign boundary with one fixed repository and explicit
  signing mode. The publisher reads deployment-owned provider inputs, never
  credentials from the build request. The signed artifact config anchors the
  platform CAS source, exact generated manifest bytes, and validated test
  payload; the publisher compares the manifest against the pre-build byte
  digest before publication. Update the digest-pinned launcher and publisher
  together; publisher requests without the new fields are rejected.

## Non-responsibilities

- It does not own the control-plane queue, lease, release ledger, or activation.
- It does not accept caller-selected commands, executables, source paths,
  credentials, registries, or build targets.
- It does not share the untrusted WASM module-build worker process.
- It does not provide a plaintext, in-process, or generation-suffixed service.

## Known Limitations / Pending Implementation

Trusted command execution requires a Linux host. Original cooperative process
groups are observed and forced on deadline or cancellation; this is not
cgroup containment. Independent nested groups and escaped descendants may
survive abrupt enclosing-process loss, and registry/KMS effects may outlive a
local process. Interrupted attempts retain their launch markers and workspace;
new owner claims use different attempt directories. Do not delete quarantined
workspaces until processes and external effects have been reconciled. Automatic
post-settlement workspace cleanup is still outstanding.


Under the accepted
[module release rollback safety decision](../../../DECISIONS/2026-08-06-module-release-rollback-safety.md),
this worker is the sole static role-bundle executor and publisher.
`rustok-build` supplies canonical role-plan/validation primitives but is not a
second static publisher. The worker must produce one canonical digest-bound
receipt covering every required server/worker role, embedded Leptos artifact,
generated registry, and browser asset. `rustok-modules` alone admits that
receipt into a release and owns rollout or recovery. The current fixed publisher
records the same native executable for its declared roles and does not provide
separately built Leptos browser assets. A separate native stage can build
embedded Admin and compile the claimed server plan with an asset digest
without publishing, but the promotion launcher does not
run that stage. In-process native lease orchestration journals server and signed build-evidence coordinates. External launcher transport, required Storefront output, actual release tests and complete signed role-bundle admission remain open. The existing signed
promotion evidence is not proof of Blog installation or removal.

## Interactions and entry points

- `src/main.rs` configures the mutually authenticated listener.
- `src/bin/rustok-static-distribution-job.rs` is the fixed native CI launcher
  invoked by the worker.
- `src/bin/rustok-static-distribution-publisher.rs` is the fixed production OCI
  evidence publisher invoked by that launcher.
- `StaticDistributionWorker` implements the `rustok-modules` executor and
  readiness ports.
- The launcher materializes the CAS sources, applies the generated Cargo and
  Rust files inside the isolated platform workspace, runs the trusted CI
  pipeline, calls the deployment-owned evidence publisher, and writes the
  bounded receipt.
- See [local documentation](docs/README.md) and the
  [module control-plane plan](../../../docs/modules/module-control-plane-consolidation-plan.md).

## External native release worker

The independent binary `rustok-native-release-worker` takes one deployment-
pinned JSON file and its exact SHA-256:

```text
rustok-native-release-worker --config /etc/rustok/native-worker.json --config-digest sha256:<digest>
```

The current launcher configuration contains:

```json
{
  "contract": "rustok.native-worker.launch",
  "endpoint": "https://native-owner.example.invalid:8443",
  "rpc_timeout_seconds": 180,
  "attempt_dir": "/var/lib/rustok/native/attempt",
  "job_config": {"path": "/etc/rustok/job.json", "digest": "sha256:<job-digest>"},
  "admin_toolchain": null,
  "request": {
    "server": {
      "lease_request": {"build_id": "<uuid>", "request_id": "<uuid>"},
      "publication_id": "<uuid>",
      "policy_revision": "<reviewed-server-policy>"
    },
    "release_request_id": "<owner-assigned-uuid>",
    "expected_worker_id": "<deployment-bound-worker-uuid>"
  }
}
```

Replace placeholders with reviewed deployment identities/digests.
`admin_toolchain` is a pinned `{"path": "...", "digest": "sha256:..."}`
config when the actual plan embeds Admin. The separate existing job config
pins the toolchain, publisher and CAS root; the attempt directory must exist,
be dedicated to the original operation and mode 0700. Configure
`RUSTOK_NATIVE_OWNER_CLIENT_CERT_PEM`, `RUSTOK_NATIVE_OWNER_CLIENT_KEY_PEM`,
`RUSTOK_NATIVE_OWNER_SERVER_CA_PEM`, `RUSTOK_NATIVE_OWNER_SERVER_DOMAIN`
with deployment-owned TLS files/domain. Registry/KMS credentials are handled
by the existing pinned publisher configuration, not the worker assignment.

Use the same config/UUIDs/private directory for an uncertain owner response.
A durable signed record is replayed without rebuilding/signing; incomplete
attempts require reconciliation, never blind retry. The owner rechecks
lease and exact ticket at actual publication stages, and independently
admits signed references. JSON stdout is the owner admission receipt; this
does not activate or install the release. External deployment must provision
trusted owner listener/resolver, CAS and actual private-key KMS/registry.
