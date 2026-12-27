# `rustok-build-publication` Crate API & Architecture Contract

## 1. Architectural Purpose & Boundaries

`rustok-build-publication` defines the shared, secret-minimizing publication and signing boundary for RusToK packages and OCI container artifacts. It provides isolated workers with digest-pinned credential brokers and cryptographic Cosign signing capabilities.

Key responsibilities:
- Acquires short-lived, scoped OCI registry credentials via external broker binaries (`CommandRegistryCredentialBroker`, `RegistryCredentialBroker`).
- Manages in-memory ephemeral credential leases (`RegistryCredentialLease`) with bounded TTL and safe Docker config generation.
- Executes cryptographic container signing with Cosign (`CosignArtifactSigner`) strictly backed by Cloud KMS key references (AWS KMS, GCP KMS, Azure Key Vault, HashiCorp Vault).
- `sign_native_server_bundle_until` signs the canonical registry/repository/digest subject, stages it in a private directory, and returns the bounded keyed Sigstore bundle matching that payload. The native publisher writes the bundle as an immutable OCI referrer; no native signature-tag lookup or alternate format.
- Normalizes and attaches signed in-toto attestations (`CosignAttestationPredicate`) for SLSA Provenance v1 and CycloneDX SBOMs.
- Orchestrates the hermetic, digest-pinned OCI publication pipeline (`publish_signed_oci_artifact`).

## 2. Bounded Credential Broker & Short-Lived Leases

To eliminate ambient credentials and secret sprawl in worker processes:
1. **Digest-Pinned Broker Execution**:
   - The credential broker program must be an absolute, regular, non-symlink file matching its pre-configured SHA-256 hash (`validate_fixed_program`).
   - Broker execution uses the shared exact Linux native child owner, a cleared environment and bounded pipes. One deadline covers spawn, pipe I/O, non-reaping exit observation and final reap, without detached reader tasks. Forced or uncertain settlement cannot authorize credentials.
2. **Short-Lived Ephemeral Leases**:
   - `RegistryCredentialLease` holds in-memory credentials bounded by `MAX_CREDENTIAL_LEASE_SECONDS` (15 minutes). It retains the verified registry and repository, and checks both when providing OCI authentication or staging Cosign credentials. Fractional time and the original monotonic ceiling bound validity; observed expiry or clock failure is sticky. `ensure_valid_for` checks the remaining operation budget.
   - Generates temporary, single-use `config.json` directories (`0700` permission on Unix) for Cosign authentication, owned by the signer and cleaned on completion, error or cancellation.
   - `Debug` implementation redacts both username and password (`<redacted>`).

## 3. Cosign Signing & In-Toto Attestation Normalization

- **Process environment**: The caller-independent, bounded `CosignSigningEnvironment` mount supplies only allow-listed provider and CA inputs. The lease owns Docker configuration; the signer owns HOME/TUF/TMP and clears all other environment. The home provides writable Sigstore TUF storage across successful calls; the calls serialize access within their original execution deadline. The cache generation is taken out of its slot before launch; only timely successful settlement returns it. Interrupted generations cannot be reused. The executable and full remaining credential lifetime are checked again after the lock and staging. Host home, credentials and trust-policy overrides are not inherited.
- **Exact target and mode**: `CosignArtifactSigner::new` binds one canonical OCI target and mandatory `CosignSigningMode` (`transparency_required` or `private_key_only`). `authorizes_target` and exact-reference validation deny foreign targets before leases, uploads or commands. Signature and attestation use the same explicit log-upload flags without fallback. `authority_digest` binds the non-secret signer identity for local receipt replay.
- **KMS-Only Key Policy**: Rejects local raw private keys or file paths; requires explicit URI schemes (`awskms://`, `azurekms://`, `gcpkms://`, `hashivault://`).
- **Registry evidence layout**: Signing and attestation select the OCI tag-based evidence format explicitly. The signature command selects the tag-based referrers mode so the owner can resolve `sha256-<subject>.sig`. Cosign may require a bundle output with its signing configuration; it writes to the same private working directory and is removed instead of becoming a receipt or trust input. Deployment must pin a Cosign binary supporting these flags. Moving to bundle-only evidence requires migrating receipt discovery and verification together.
- **Standardized Attestation Predicates**:
  - `SlsaProvenance`: `https://slsa.dev/provenance/v1`
  - `CycloneDx`: `https://cyclonedx.org/bom`
- **Predicate Normalization**:
  - Validates that SLSA evidence contains valid `_type == "https://in-toto.io/Statement/v1"`, matching predicate type, and non-empty subject.
  - Extracts the inner predicate payload so that `cosign attest --predicate` constructs the final canonical in-toto statement over the OCI manifest subject without nested double-enveloping.
  - Temporary predicate files are written create-only inside the same private work directory as the Docker configuration.

## 4. Hermetic OCI Publication Pipeline

`publish_signed_oci_artifact(...)`:
- Verifies canonical signer-target equality before acquiring credentials or initiating network operations, then checks readiness.
- Uses one absolute monotonic deadline for preparation, credential acquisition, OCI publication, Cosign signing and attestation, and signature lookup. Preparation consumes the same budget, and Cosign is not launched if preparation used it up. Synchronous validation and staging calls are not preempted.
- Returns `SignedOciArtifactPublicationReceipt` with pinned digests for both the package artifact and the Cosign signature manifest.
- Translates underlying transport and CLI errors into bounded error variants (`Rejected`, `TimedOut`, `Unavailable`) without leaking credential material or subprocess output.

## 5. Universal Logic Dimensions Verification

1. **Preconditions & Bounds**:
   - Program binaries and digests validated prior to execution; rejects symlinks and invalid SHA-256 strings.
   - Minimum TTL rounds up to whole seconds; requests above the 15-minute ceiling are rejected, not shortened. Broker output is bounded to 16 KiB. Before the OCI upload, the actual lease lifetime must cover the remaining monotonic deadline.
   - Timeouts strictly non-zero and tracked via monotonic deadlines.
2. **Branch Completeness & Anti-Swallowing**:
   - Malformed SLSA statements or invalid CycloneDX JSON rejected immediately before calling Cosign.
   - Process spawn, I/O pipe, and exit status failures map to explicit, typed `RegistryCredentialError` or `CosignSigningError`.
3. **State Transition Integrity**:
   - Subprocesses managed by the shared Linux native child owner, with non-reaping group observation, bounded forced stop and independent abandonment reap. Cancellation is not proof of termination.
   - One directory guard attempts cleanup on success, error and task cancellation; a process killed without running destructors cannot guarantee cleanup.
4. **Side-Effect Completeness**:
   - One private working directory per Cosign invocation is created in system temp with a random UUID and restrictive Unix permissions (`0700` directory, `0600` input files).
   - Best-effort private directory unlinking reduces credential sprawl; failures are logged. Escaped descendants, open descriptors, host loss and registry/KMS effects are not certified by local process settlement.
5. **Algorithmic Correctness**:
   - Strict SHA-256 streaming verification of binaries before launch.
   - Safe deadline remaining calculation preventing negative underflow.
6. **Order of Operations & Concurrency**:
   - Artifact pushed to OCI registry and digest resolved before signing begins.
   - Signature manifest and attestations attached in sequence before returning the verified publication receipt.
