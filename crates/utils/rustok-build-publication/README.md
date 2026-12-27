# rustok-build-publication

For full public interface and credential contracts, see [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-build-publication` owns the shared secret-minimizing credential and
signing adapters used by isolated RusToK build publishers.

## Responsibilities

- Invoke one digest-pinned deployment credential broker with a bounded
  current-only request/response contract under one monotonic exchange deadline
  and the shared native child owner.
- Keep short-lived registry credentials in memory and expose only scoped OCI
  authentication or a private temporary Cosign configuration. The lease is
  bounded by both the wire expiry and its original monotonic ceiling. The signing
  task owns the directory containing its configuration and predicate until
  normal completion, failure or task cancellation.
- Invoke one digest-pinned Cosign executable with an approved KMS reference,
  exact canonical OCI repository, mandatory deployment-selected signing mode,
  allow-listed mounted provider inputs, closed standard streams, and the
  original bounded deadline. Reuse the private TUF cache only after observed timely success;
  interrupted commands discard their cache generation.
- Re-hash fixed broker and signer executables before every use.
- Provide one shared validation primitive for other isolated worker helpers
  that must be absolute, non-symlink regular files with an exact SHA-256
  identity.

## Non-responsibilities

- It does not choose build commands, registry destinations, OCI artifact shapes,
  promotion policy, source materialization, databases, or long-lived secrets.
- It does not accept raw private keys, file-backed signing keys, caller-selected
  programs, plaintext credentials in requests, or version-suffixed fallback
  contracts.

## Known Limitations / Pending Implementation

Trusted broker and signing command execution requires a Linux host to check
the original cooperative process group and create private inputs. An abandoned
process is requested to stop; this is not kernel whole-tree containment or
proof of remote registry/KMS quiescence. Cleanup is best effort on ordinary
return or cancellation; abrupt host or process loss, open file descriptors,
escaped descendants, and failed filesystem cleanup can retain access or leave
private files. Deploy with isolated, protected temporary storage. The separate disposable TLS Distribution/Vault Transit fixture establishes local
provider-backed signing and independent verification, not production deployment.
Production provider IAM, network/CA provisioning and public transparency-log
acceptance are separate deployment evidence. Failed signing can leave an OCI
artifact or partial evidence; it never returns a successful signed receipt.

## Interactions and entry points

- `CommandRegistryCredentialBroker` acquires one repository-scoped lease.
- `RegistryCredentialLease` supplies scoped OCI/Cosign authentication.
- `CosignArtifactSigner` signs one exact digest-pinned OCI subject only in its
  deployment-pinned repository and explicit `CosignSigningMode`. The native
  bundle method requires private-key-only KMS signing and returns the bundle
  for immutable OCI referrer publication; verification is independent.
- See [local documentation](docs/README.md).
