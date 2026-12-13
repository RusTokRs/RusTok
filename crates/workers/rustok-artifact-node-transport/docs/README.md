# Artifact node transport

`rustok-artifact-node-transport` supplies independently composed
mTLS gRPC services for the owner reconciliation port. `ArtifactNodeService`
is the node-agent framing and carries a protocol revision plus JSON-encoded
Rust-owned assignment, heartbeat receipt, and report contracts.

Every RPC extracts PeerCertificateFingerprint from the verified mTLS leaf
certificate. ModuleArtifactNodeAgentAuthenticator maps that fingerprint to one
deployment-owned node and agent identity. Claim commands are created from that
identity, while heartbeat commands use its agent identifier. Reports must echo
both the mapped node and agent identity before the owner sees them. Payload
fields cannot select a node, agent, installation, release, or policy.
The owner now binds a physical CAS generation UUID to each claim (including
an explicit legacy absence). The work item and report carry an optional
`payload_generation_id`; omission preserves the existing legacy JSON and
report idempotency digest. A strict old reader rejects a generation-bearing
item rather than silently accepting it. Upgrade both controller and agents
and drain old claims before enabling the generation CAS composition. The
owner validates the same persisted locator on replay, heartbeat and report.

`NativeDistributionAgentService` uses the same bounded envelopes with a
separate protocol revision (1), allowlist and native rollout DTOs. The
certificate's node UUID must match the topology node ID. The RPC derives the
owner lease key from that UUID and the configured agent label; a native report
must echo the exact node and `assignment.claimed_by_agent` from its work item.
Renews use the derived principal and never accept a caller-selected agent ID.
The service cannot select desired work, materialize an executable, switch
traffic or request recovery. It honors the controller's configured message
limit up to one MiB.

`ClaimPreparation` is an additive native RPC using the same authenticated
command shape. The owner offers only pending roles, plus failed roles that
are eligible for preparation during degraded recovery. Prepared, healthy and
active roles remain available to the full native executor, not the preparer.

`ArtifactNodeReconciliationService.ReconcileTopology` is the operator-only
surface. Its body has an expected durable-state revision, deployment intent revision (wire field `policy_revision`),
idempotency UUID, and strict JSON `ModuleArtifactNodeTopologySnapshot`; it
has no actor, release, payload, capability, tenant, or readiness field. The
service derives the audit actor from its mTLS certificate, enforces that every
target node belongs to the immutable certificate scope, and gives the snapshot
to a request-scoped resolver. The transport copies the snapshot's canonical
topology digest into the owner command, so it is included in the idempotency
identity and must equal the resolver output. The owner then reloads the full
admitted installation identity under transaction before it creates any
assignment.

Claim, report and operator requests use `WorkerAdmission`. Lease heartbeats
use the listener deadline and per-connection limit without waiting for that
semaphore. Authentication,
fingerprint mapping, malformed JSON, owner validation, conflicts, and
unavailable state map to gRPC statuses without exposing storage errors.
`ArtifactNodeGrpcService::into_tonic_service` and
`ArtifactNodeReconciliationGrpcService::into_tonic_service` each enforce a
one MiB message ceiling. The former is composed only by
`rustok-artifact-node-controller`; the latter only by
`rustok-artifact-node-reconciler`.

The transport intentionally does not materialize an assignment or execute a
sandbox. A node-agent process must separately consume its one work item,
perform only the allowed materialization and health action, and return its
owner-fenced observation through the agent service. No transport service
is a topology source or an application-server background task.

The request intent and owner-issued assignment readiness revision are distinct.
The owner binds the latter to exact topology and admitted identities; agent
reports echo the owner-issued revision. Neither is a tenant authorization token.

For the native wire test, use a disposable CA and two client identities
signed by it. Place `ca.crt`, `server.crt` (SAN `localhost`), `server.key`,
`allowed.crt` / `allowed.key`, and `unlisted.crt` / `unlisted.key` in the
directory named by `RUSTOK_NATIVE_AGENT_TEST_TLS_DIR`. Store the allowed leaf
certificate's DER SHA-256 fingerprint as lowercase `sha256:<hex>` in
`allowed.sha256`. Do not reuse deployed keys.

```sh
cargo test -p rustok-artifact-node-transport --lib -- --ignored --exact \
  native_server::tests::native_rpc_requires_its_own_certificate_and_binds_claim_heartbeat_and_report
```
