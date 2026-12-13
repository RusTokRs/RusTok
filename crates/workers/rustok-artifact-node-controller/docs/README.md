# Artifact node controller

`rustok-artifact-node-controller` is the deployment composition for the
current artifact-node mTLS transport. It requires the following controller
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
The explicit native identity scope `drain` can submit clean predecessor exit
to the owner journal. Preparation and execution certificates cannot use this
RPC. The supervisor certificate cannot claim, renew or report assignment
work. Node and actor are taken from its mTLS identity, not from the payload.
Recording the receipt does not permit starting the replacement.
The dynamic agent framing is unchanged.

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
