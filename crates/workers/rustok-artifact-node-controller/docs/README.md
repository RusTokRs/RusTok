# Artifact node controller

`rustok-artifact-node-controller` is the deployment composition for the
current artifact-node mTLS transport. Serving agent assignments requires the following controller
configuration:

- `RUSTOK_ARTIFACT_NODE_CONTROLLER_DATABASE_URL` for the owner database;
- At least one agent identity map. The dynamic map
  (`RUSTOK_ARTIFACT_NODE_CONTROLLER_AGENT_IDENTITIES_JSON`) is a non-empty
  JSON array of `certificate_fingerprint`, `node_id`, and `agent_id` objects.

Each fingerprint is canonical lowercase `sha256:<64 hex>` and can occur only
once. Multiple rotating certificates may map to the same immutable node/agent
principal. Unknown fields, an empty map, invalid node UUID, invalid agent ID,
or duplicate certificate identities deny startup.

Set `RUSTOK_ARTIFACT_NODE_CONTROLLER_NATIVE_AGENT_IDENTITIES_JSON` to a
separate non-empty identity map to enable native assignments. Native entries
accept an optional `scope`: `preparation` (the default) allows only preparation
claims and Prepared/Failed reports without health evidence; `execution`
explicitly grants full native claims and execution reports. Keep the future
executor's certificate out of preparer processes. A dynamic allowlist entry
alone grants no native access. Each unset map disables its service; a
present malformed or empty map denies startup.

The configured node UUID must match the topology node ID. A native lease
key is bound to the node, agent label, and scope. Certificate rotation within
the same scope preserves the principal; changing scope does not transfer a
lease. Drain or let existing native claims expire before deploying this
controller revision: it does not reuse the former unscoped lease keys.
Update native agents together with the controller for native protocol revision 3.
Work now carries the recorded predecessor rollout ID. An absent predecessor
identity is not proof that a previous process has stopped.
The explicit native identity scope `drain` can claim an already approved stop
for its exact running predecessor and submit clean exit using the same dispatch
key. Preparation and execution certificates cannot call these RPCs. The drain
certificate cannot claim, renew or report native assignment work. Node and
actor are taken from mTLS, not the payload. Dispatch is a single attempt with
a bounded lease and exact replay, not permission to choose or start a replacement.
The controller does not create the operator's maintenance decision.
The separate `ClaimSuccessorLaunch` RPC requires the native execution
identity, not the drain or preparation identity, and the exact signed
evidence digest. It may dispatch only the current owner-authorized candidate
after a recorded clean stop. This grant cannot claim workers or traffic.
The dynamic agent framing is unchanged.

## Installer controller identity

Opt in with `RUSTOK_ARTIFACT_NODE_CONTROLLER_INSTALLER_IDENTITY_JSON`.
The deployment supervisor supplies a bounded JSON object with `release`
(the signed operations-tool release), `trusted_signer_public_key` (base64
Ed25519 key from independent provisioning), and
`allowed_certificate_fingerprints` (dedicated installer peer fingerprints).
The controller checks the signature, validity, owner protocol, and the
digest of its opened image before exposing the endpoint. Linux reads the
running executable handle through `/proc/self/exe`; on Windows the running
image path must be protected by the provisioning account. This is process
identity, not hardware attestation. Installer fingerprints cannot also occur
in either agent map.

With only installer identity configured, the controller listens without
any database connection; an ambient database URL is not consumed. A live
probe requires mTLS and a fresh nonce, and returns only the exact signed
operations release identity. It cannot prepare targets, accept a deployment,
report health, or grant activation. Never reuse agent or supervisor
certificates for installer clients.

The live integration checks an actual controller binary and rejects
a different signed executable digest and an unlisted peer. Use the isolated
TLS fixture from the [transport guide](../../rustok-artifact-node-transport/docs/README.md)
with `RUSTOK_INSTALLER_CONTROLLER_TEST_TLS_DIR`:

```sh
cargo test -p rustok-artifact-node-controller --test installer_identity -- --ignored
```

The shared listener uses the `RUSTOK_ARTIFACT_NODE_CONTROLLER` prefix:

- `RUSTOK_ARTIFACT_NODE_CONTROLLER_LISTEN_ADDR`;
- `RUSTOK_ARTIFACT_NODE_CONTROLLER_SERVER_CERT_PEM`;
- `RUSTOK_ARTIFACT_NODE_CONTROLLER_SERVER_KEY_PEM`;
- `RUSTOK_ARTIFACT_NODE_CONTROLLER_CLIENT_CA_PEM`.

Optional shared listener limits are `REQUEST_TIMEOUT_MS`,
`ADMISSION_TIMEOUT_MS`, `CONCURRENCY_LIMIT`, and `MAX_MESSAGE_SIZE`, using the
same prefix. The maximum message size is one MiB. There is no plaintext
listener, client-selected principal, topology configuration, in-process
fallback, artifact materialization, sandbox connection, or application-server
background task in this component.
