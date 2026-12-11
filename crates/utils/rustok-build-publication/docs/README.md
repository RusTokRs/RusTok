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
duration. It returns only `rustok.registry_credential.response` for the same
destination, a bounded username/password pair, and an expiry no more than
fifteen minutes in the future. Fractional minimums round up, and minimums that
exceed the ceiling fail closed. Before OCI writes, the publisher checks that
the actual remaining lease lifetime covers the rest of the publication budget.
Unknown fields, cross-repository responses,
expired leases, oversized output, command failure, and timeout fail closed.
The lease retains its checked registry and repository. OCI authentication
and the Cosign Docker configuration are provided only after checking the
exact destination again. The broker environment and stderr are discarded. One exchange deadline covers
request writing, bounded response reading and process exit. Timeout, failure
or cancellation closes the pipes and drops the broker child.

Cosign accepts only approved cloud/HSM KMS URI schemes. Registry credentials
are materialized into a private per-command Docker configuration, passed
through an otherwise cleared environment. The configuration and optional
predicate are create-only files in one private directory, cleaned on return
or task cancellation. This does not guarantee cleanup after abrupt process
termination. The shared contract has no raw-key, environment-secret,
alternate executable, or generation-suffixed path.

Target verification includes broker framing, expiry/repository rejection,
program mutation, KMS-reference rejection, bounded command behavior, and
private-config cleanup. During the current shared-worktree implementation only
the explicitly allowed formatting, diff, and metadata checks are run.
