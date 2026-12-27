# Build publication foundation

This support crate is shared by untrusted module-build publication, owner-receipted
Alloy publication and the trusted static-distribution evidence publisher. It prevents credential
broker and Cosign process handling from diverging between workers.

The credential broker executable and Cosign executable are absolute,
non-symlink regular files bound to lowercase SHA-256 digests. Their bytes are
re-hashed at construction, readiness, and every invocation. Neither executable
is selected by a build request.

`validate_fixed_program` is the shared closed validation primitive for another
deployment-owned helper at an isolated worker boundary. It gives the OCI-job
launcher the same absolute-path, non-symlink, and exact-digest invariants as
the broker and Cosign executable instead of duplicating that security logic.

The broker receives one bounded JSON request with contract
`rustok.registry_credential.request`, registry, repository, and minimum lease
duration (rounded up for the wire). It returns only `rustok.registry_credential.response` for the same
destination, a bounded username/password pair, and an expiry no more than
fifteen minutes in the future. Fractional minimums round up, and minimums that
exceed the ceiling fail closed. The actual fractional time remaining at acceptance must satisfy the requested minimum; an expiry rounded down below the request is rejected. The local lease retains its original monotonic ceiling in addition to the wire expiry. An observed expiry or clock failure is sticky; a backward clock step cannot extend the original ceiling or revive an expired lease. Before OCI writes, the publisher checks that
the actual remaining lease lifetime covers the rest of the publication budget.
Unknown fields, cross-repository responses,
expired leases, oversized output, command failure, and timeout fail closed.
Independent initial-admission pull workers use the same bounded process
exchange with the distinct `rustok.registry_credential.pull.request` and
`rustok.registry_credential.pull.response` contracts. A publication response
cannot satisfy a pull request, and the distinct `PullRegistryCredentialLease`
cannot be supplied to publication/signing APIs. The deployment issuer must
grant only pull access for the requested repository; the worker never accepts
a broker chosen by an application or a catalog record.
The lease retains its checked registry and repository. OCI authentication
and the Cosign Docker configuration are provided only after checking the
exact destination again. The broker environment and stderr are discarded. One monotonic exchange deadline covers validation, spawn, request writing,
bounded response reading, non-reaping exit observation and final reap. The
shared `rustok-runtime` child owner retains the original process before pipe
adaptation. Linux observes cooperative group membership; a leader exit with
live residual members is not a result. Timeout, failure or cancellation
closes pipes and requests bounded forced settlement, or transfers the exact
child to the independent abandonment reaper. No output from an uncertain
exchange becomes credentials.

Cosign accepts only approved cloud/HSM KMS URI schemes. A signer is constructed
with an immutable exact canonical OCI target; the same Modules-owned validator
is used by verifier routes. The publication helper rejects a different target
before readiness, credential acquisition or upload. Direct signature and
attestation calls reject another repository before staging or invoking Cosign.
The non-secret authority digest binds executable digest, key reference, target
and mode for exact local build-result replay; changing one requires owner
reconciliation of old attempts, not republishing. Both operations explicitly
select one `CosignSigningMode`:

- `transparency_required`: legacy OCI-tagged evidence with `--use-signing-config=false`
  and `--tlog-upload=true`; a failed signing attempt does not try private mode.
- `private_key_only`: the same digest-pinned OCI evidence format with
  `--use-signing-config=false` and `--tlog-upload=false`. Use only a separate
  first-party repository with its independently mounted `private_kms_key`
  verifier route. Private registry authentication is not approval to use this mode.

Registry credentials are materialized into a private per-command Docker config.
Cosign runs with a cleared environment and a private HOME/TUF/TMP directory.
Deployments needing a custom CA or provider workload identity can mount the
optional absolute signing environment file (a regular JSON array of objects
with `name` and `value`, at most 48 inputs and 64 KiB). For example:

```json
[
  {"name":"SSL_CERT_FILE","value":"/run/trust/registry-ca.pem"},
  {"name":"AWS_ROLE_ARN","value":"arn:aws:iam::123456789012:role/module-signer"},
  {"name":"AWS_WEB_IDENTITY_TOKEN_FILE","value":"/run/identity/token"}
]
```

The supported names are limited to provider identity/credentials, CA paths,
proxy configuration and Vault transit mount selection. See
[`signing_environment.rs`](../src/signing_environment.rs). Unknown or repeated
names, relative credential/CA paths, arbitrary process overrides, `DOCKER_CONFIG`,
`COSIGN_REPOSITORY`, `PATH`, `HOME`, TLS bypasses and Sigstore root overrides
are rejected. Explicit Vault and Azure provider authorities require HTTPS.
Absence of the mount means no extra environment. Provider tokens
are read from a protected deployment mount, never from request data or logged.
The signer snapshots the inputs at construction; restart/recreate it to apply a
changed mount. Mounted credential files referenced by providers may rotate, but explicitly
selected files/directories must remain available at readiness and before
Cosign execution; missing mounts fail closed instead of selecting defaults.
A protected static publisher mount must not be mounted into unrelated build
sandboxes; the deployment must enforce OS/provider identity isolation. The
Rust HTTP publisher also requires its own trusted registry CA in the deployed
system trust store; the Cosign child mount does not modify the parent TLS stack.
 The configuration and optional predicate are create-only files in one private
directory, staged after acquiring the signer-local cache lock. Before spawn,
the signer re-hashes the executable and rechecks that the exact lease covers
the remaining original deadline. The same deadline covers waiting for the
lock, staging, spawn, exit and final lease check. The shared runtime child
owner is used for Cosign too. A cache generation is taken out of its slot
before the command; only timely successful exit and current lease evidence
return it. Timeout, nonzero status, uncertain settlement and cancellation
discard that generation, so the next invocation cannot reuse its directory.
Private files are removed best-effort on return or cancellation; cleanup
failure is logged without credential contents. None of these checks prove
whole-tree or host-failure containment, remote provider quiescence or absence
of retained descriptors. Trusted broker/signing execution requires Linux. The shared contract has no raw-key, caller-controlled environment,
alternate executable, or generation-suffixed path.

Scoped verification covers broker framing, fractional/monotonic expiry, repository rejection, program mutation during lock waits, residual group members, cancellation, cache-generation rotation, and private-input cleanup with local test programs. The opt-in [KMS publication fixture](../../../../scripts/verify/run-kms-publication-fixture.py) exercises the real shared adapter and independent verifier against disposable TLS Distribution and Vault Transit. The local fixture passed on base `9cd03048f3` with Distribution 2.8.3,
Cosign 3.1.7 and TLS Vault Transit 1.20.4. It creates a non-exportable ECDSA
key, uses a token scoped to that key, records three actual Vault signing
responses, verifies the artifact and signature manifest bytes by digest, and
checks independent private-policy acceptance and transparency-policy denial.
It rejects a foreign repository before the broker and rejects an unauthorized
Vault identity without a signed receipt. Use the optional `--publication-test-binary`
and `--verification-test-binary` options to replay exact prebuilt fixture tests
without waiting for Cargo after the local credentials are issued.
Production provider IAM, public transparency-log acceptance and whole-tree containment remain external verification.
