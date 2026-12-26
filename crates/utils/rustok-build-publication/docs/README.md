# Build publication foundation

This support crate is shared by the untrusted module-build publication path and
the trusted static-distribution evidence publisher. It prevents credential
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

Cosign accepts only approved cloud/HSM KMS URI schemes. Registry credentials
are materialized into a private per-command Docker configuration, passed
through an otherwise cleared environment. The configuration and optional predicate are create-only files in one private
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
of retained descriptors. Trusted broker/signing execution requires Linux. The shared contract has no raw-key, environment-secret,
alternate executable, or generation-suffixed path.

Scoped verification covers broker framing, fractional/monotonic expiry, repository rejection, program mutation during lock waits, residual group members, cancellation, cache-generation rotation, and private-input cleanup with local test programs. Real registry/KMS integration and whole-tree containment remain external verification.
