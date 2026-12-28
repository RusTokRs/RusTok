# rustok-module-build-transport

This support crate provides typed mTLS gRPC adapters for the owner-owned
`rustok_modules::ModuleBuildWorker` and
`rustok_modules::ModuleStaticDistributionExecutor` ports. It contains the
single current protobuf framing plus control-plane client and worker-side
server adapters for both build boundaries.

`rustok-modules` owns request/result validation, durable queueing, leases, and
terminal result persistence. Separately deployed workers own source
materialization, isolated execution, and build tooling. A transport error is
returned to the owner path; it never authorizes server-local Cargo execution or
records a false terminal build result.

See [local documentation](./docs/README.md) and the
[control-plane plan](../../../docs/modules/module-control-plane-consolidation-plan.md).


Module builds use only `ExecuteClaimedBuild` and `RecoverCompleted`.
Both require the exact owner execution fence in request and response. The
recovery path cannot invoke execution. The old `ExecuteBuild` method is not
available for module builds; stop existing dispatchers/workers and update
together. Reconciliation maps to ABORTED and invalid framing to INVALID_ARGUMENT;
worker internals are not returned to clients. Static distribution is unchanged.


The separate native owner gRPC service uses worker-to-owner mTLS. The
`native-owner-host` feature is for the trusted owner process only; its
resolver binds certificate fingerprints to workers and host-assigned release
contexts. External workers use `GrpcNativeBuildOwner` without that feature.
See [CRATE_API.md](CRATE_API.md#native-owner-transport).

Before a worker obtains external publisher credentials, the owner must
reserve one exact server signing attempt and confirm its canonical inventory.
The worker checks the same reservation at each external publisher boundary;
a valid lease by itself is insufficient. The separate server grant and live
lease are rechecked, and the verified receipt must settle the same attempt.

The final complete bundle also has a separate worker-generated attempt UUID
and durable owner reservation of the exact qualified payload. Replacing the
owner process or losing a ticket cannot authorize a rival attempt. Signed
journal recovery submits only the original admission; the owner independently
verifies the same payload against the immutable reservation.

## Trusted native owner host

Build the standalone trusted listener explicitly:

```text
cargo build --locked -p rustok-module-build-transport --features native-owner-host --bin rustok-native-owner-host
rustok-native-owner-host serve --config /etc/rustok/native-owner.json --config-digest sha256:<digest>
```

The pinned host file has one current shape (replace placeholders with the
actual deployment trust material, paths and reviewed registry):

```json
{
  "contract": "rustok.native-owner.host",
  "cas_root": "/srv/rustok/source-cas",
  "signature_policy": {
    "policy_revision": "approved-native-policy",
    "registry": "registry.example.invalid",
    "repository": "native/candidates",
    "signer_identity": "reviewed-public-key",
    "public_key_path": "/etc/rustok/native-signer.pub",
    "public_key_digest": "sha256:<digest>",
    "trusted_root_path": "/etc/rustok/trust.json",
    "trusted_root_digest": "sha256:<digest>",
    "require_transparency_log": false,
    "require_signed_timestamp": false
  },
  "cosign_program": "/opt/rustok/bin/cosign",
  "cosign_digest": "sha256:<digest>",
  "verification_timeout_ms": 120000,
  "renewal_concurrency": 4,
  "registry_credentials": {"mode": "anonymous"}
}
```

Select transparency/timestamp requirements from the actual independent
review, not from the worker. For private registry reads use
`{"mode":"basic_files","username_file":"/run/secrets/registry-user","password_file":"/run/secrets/registry-token"}`
with private file modes and read-only repository-scoped credentials; the
verifier uses the reviewed key and never needs a private signing key.
Mount the source CAS, pinned trust files and executable. Apply the Modules
owner migrations before starting. Supply `RUSTOK_NATIVE_OWNER_DATABASE_URL`
only to this trusted host, and the listener env variables
`RUSTOK_NATIVE_OWNER_LISTEN_ADDR`, `SERVER_CERT_PEM`, `SERVER_KEY_PEM`,
`CLIENT_CA_PEM`, `REQUEST_TIMEOUT_MS`, `ADMISSION_TIMEOUT_MS`,
`CONCURRENCY_LIMIT`, `MAX_MESSAGE_SIZE` (all with that prefix).
Select a request deadline sufficient for the exact artifact/evidence
verification; use the native 4 MiB message ceiling for full descriptors.
The worker uses separately provisioned client certificate/key, CA and
server domain. A CA-trusted but unregistered leaf is not authorized.

Provision grants with the trusted operator, not the worker or automatic
startup:

```text
rustok-native-owner-host authorize --config /etc/rustok/reviewed-operation.json --config-digest sha256:<digest>
```

The file contract is `rustok.native-owner.authorization` and its
`command` is one tagged operation. For example register the exact
SHA-256 DER leaf fingerprint as a worker:

```json
{
  "contract": "rustok.native-owner.authorization",
  "command": {"action":"register_peer","peer":{
    "worker_id":"<worker-uuid>","fingerprint":"sha256:<leaf-der-digest>","enabled":true
  }}
}
```

An `assign` operation contains `assignment.identity` (admitted
`build_id`, `lease_request_id`, `publication_id`, platform
`context` with release `idempotency_key`, database-wall-clock
`expires_at_ms`, independently reviewed `authority` including
`publication` authority, exact required roles and expected build-input
digest), and explicit `assignment.grants` booleans
`lease`, `server_publication`, `qualification`,
`bundle_publication`, `admission`. These values are deployment-owner
decisions, not copied from worker evidence. The actual Rust contract
is `NativeOwnerAssignment` in rustok-modules. Change grants with
`change_grants` (build UUID, expected and desired complete grants);
revoke or rotate a leaf with `change_peer` (expected and desired
complete peer binding). An exact registration replay never reenables
a revoked certificate; an assignment replay returns existing current
grants and never updates its reviewed identity or expiry. The operator
should have a separately restricted DB credential; the listening
process needs authorization table reads/locks, not provisioning rights.
For PostgreSQL a role with SELECT and UPDATE privilege on an immutable
identity column can acquire the row lock without permission to alter
grant/fingerprint columns. SQLite is confined to the trusted owner
process/file boundary. No worker-facing RPC accepts these commands.

### Independent installation preflight

After complete native release admission, the trusted operator may provision
an exact grant through the existing `authorize` command, with action
`approve_install` and a `grant` containing `request` (platform command
context, build UUID, admission UUID, target UUID and expected signed payload
digest), independently reviewed qualification authority, and
`expires_at_ms`. Withdraw with `revoke_install` and the exact `expected`
grant. A worker claim or existing signed admission grants no install right;
approval replay cannot restore a withdrawn grant.

Use the trusted executable on the verification host:

```text
rustok-native-owner-host prepare-install --config /etc/rustok/install-check.json --config-digest sha256:<digest>
```

The single current pinned JSON shape is
`{"contract":"rustok.native-owner.installation","host_config_path":"/etc/rustok/native-owner.json","host_config_digest":"sha256:<digest>","request":{...}}`.
The nested request must exactly match the operator grant. The host config
is the existing reviewed OCI/Cosign trust configuration; this action needs
only the trusted DB and read-only registry access, no listener or signing
key. It re-verifies the admitted artifact, full executable inventory and
all signed evidence under the existing live independent-grant monitor and
conservative database-clock deadline, then checks the grant again. A stalled
preflight does not wait for an unresponsive registry after withdrawal or
expiry, and no sealed selection escapes. The JSON it prints
is a descriptive binding, not a credential or an installed/active release.

On a prepared target, explicitly stage the admitted bytes (not start or
install a process):

```text
rustok-native-owner-host stage-install --config /etc/rustok/install-check.json --config-digest sha256:<digest> --instance-root /srv/rustok/instance
```

This reuses the same pinned request and preflight. The existing committed
instance marker must match the independently reviewed target UUID. The owner
streams the exact signed server and optional Iggy blob from the digest-pinned
registry reference into private bounded downloads, rejects substitutions and
length mismatches, monitors the live grant and conservative database-clock
expiry during the transfer, and rechecks grant/serving base before publishing
any new verified cache entries. Withdrawal aborts a stalled transfer without
requiring the registry to respond. The runtime's existing deployment cache is the only
output namespace; replay verifies existing bytes and never overwrites an
unexpected entry. The binding printed on success is still descriptive.
No role rollout, serving activation, executable launch, or migration is
performed. Worker RPC has no staging or installation operation.

After the complete signed inventory is present in the target cache, prepare
exactly the independently selected role set using the existing runtime
materializer:

```text
rustok-native-owner-host materialize-install --config /etc/rustok/install-check.json --config-digest sha256:<digest> --instance-root /srv/rustok/instance
```

This action re-verifies the admitted release and grant, requires every
signed layer to remain in the exact cache, and uses the admission's signed
payload digest, reviewed role artifact digests and installation idempotency
UUID as the existing runtime bundle/role/operation coordinates. It cannot
choose an unreviewed role or treat an OCI manifest digest as executable bytes.
The returned array uses existing local `RoleMaterializationReceipt` objects;
each role and operation journal is re-read before success. A revoked grant,
missing companion, corrupt artifact or journal fails closed. No distribution
release or rollout is registered and no executable is started. Prepared bytes
are inert, not a serving or install credential.

The separate explicit process-only check consumes prepared roles without
starting a service:

```text
rustok-native-owner-host probe-install --config /etc/rustok/install-check.json --config-digest sha256:<digest> --instance-root /srv/rustok/instance
```

It verifies all selected role files and exact journals and uses a private
verified snapshot of their common executable. It runs the same offline
startup challenge used by the node agent, with cleared inherited environment,
bounded output/deadline and explicit owned-child settlement. It compares
the fresh response's composition revision/hash with the independently
reverified signed release-test evidence. The owner checks the independent
target grant during observation and before returning; withdrawal or failure
cannot yield successful evidence. The probe does not open the application
database, migrate, seed, bind serving listeners, activate roles or grant a
rollout. Running an independently reviewed binary as the operator is not a
sandbox; use the dedicated operations account and its protected instance root.

To perform the complete local preparation with one independently reviewed
selection, rather than re-run registry preflight for each individual step:

```text
rustok-native-owner-host prepare-local-install --config /etc/rustok/install-check.json --config-digest sha256:<digest> --instance-root /srv/rustok/instance
```

This uses the same exact target, pinned configuration and independent
operator grant. It stages every signed executable, materializes only the
reviewed roles, then runs the same bounded offline challenge. Only successful
completion of all three stages prints the binding, existing role receipts,
exact distribution evidence and fresh process-only observation together. A failed operation can leave inert
digest-addressed cache entries and role journals; replay the same request and
target to reuse them, not a different installation ID. There is no new state
machine, migration/seed, application-readiness claim or serving activation.

For the independent bootstrap supervisor, the returned
`distribution_evidence` is the existing static-distribution evidence shape.
It uses the exact signed bundle OCI manifest digest and executable role
digests; the local prepared bundle namespace remains the distinct payload
digest. The single native signed build-evidence artifact contains both SBOM
and provenance and is referenced in both existing fields (no synthetic
separate evidence objects). The supervisor, not the worker, fills and signs
the remaining existing bootstrap receipt (including migration/data review).

Before handing that independently signed receipt to the existing installer,
check it against the exact admitted and locally prepared native target:

```text
rustok-native-owner-host verify-bootstrap-install --config /etc/rustok/install-check.json --config-digest sha256:<digest> --instance-root /srv/rustok/instance
```

Provision the existing installer trust settings
`RUSTOK_INSTALL_BASE_DISTRIBUTION_RECEIPT` (absolute signed receipt path) and
`RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY` (independent supervisor key)
outside worker input. The owner verifies the existing signature, validity
using its DB clock, exact actual native references/source/composition, and
prepared target with a fresh offline probe. It prints only the existing
receipt digest after a final grant/time check. No receipt is imported, no
static-distribution ID is synthesized, and no migration/data contract,
application health or rollout is asserted by this check. The existing
installer must still independently verify and import the signed receipt
under its own target and migration/recovery admission.

After the existing installer has imported that independently signed
bootstrap receipt in the target owner ledger, verify its actual readback:

```text
rustok-native-owner-host verify-imported-bootstrap-install --config /etc/rustok/install-check.json --config-digest sha256:<digest> --instance-root /srv/rustok/instance
```

The same signed receipt/key settings are used, plus the explicitly
provisioned `RUSTOK_NATIVE_INSTALL_TARGET_DATABASE_URL` (not the native
publication owner database by default). The command checks the actual
current admitted bootstrap preparation, release, verification admission,
exact stored signed receipt digest and the existing installer's instance
UUID actor, before and after a fresh offline probe. It returns the existing
owner-resolved `ModuleStaticDistributionInstallBinding` only after another
grant/signature/time check. An unimported, replaced, foreign or noncurrent
receipt is denied. The read-only observation cannot import or mutate the
ledger or authorize migration, recovery, health or serving. The existing
installer and rollout owners retain those responsibilities.
