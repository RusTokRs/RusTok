# `rustok-verification-worker` API & Architecture Contract

## Role
Isolated execution boundary for OCI artifact trust verification. Operates as an independent background worker outside `apps/server` and runtime modules. Verifies Cosign signatures, SLSA provenance attestations, CycloneDX Software Bills of Materials (SBOM), and license/vulnerability policies against platform-defined trust roots before artifact admission.

## Public surface
- `CosignTrustVerifier`: Concrete adapter for running bounded Cosign verification commands against OCI artifacts and parsing in-toto statements.
- `CosignExecutionEnvironment`: Explicit deployment environment name selection and private per-generation child HOME/TUF configuration; no request-controlled environment.
- `VerificationPolicy`: Strongly typed verification policy specifying active and retiring trust roots, allowed builders, repositories, refs, build types, licenses, CycloneDX versions, and vulnerability severity ceilings.
- `VerificationTrustRoots`, `VerificationTrustRoot`, `VerificationRetiringTrustRoot`: Active trust root specification (keyless Sigstore with OIDC issuers, KMS with transparency verification, or explicitly repository-scoped private first-party key trust) with optional time-bounded retiring root for zero-downtime key rotation.
- `TrustRepository`: Exact canonical OCI registry/repository identity required for every policy.
- `VerificationRouter<V>`: Validates a bounded, non-overlapping deployment routing table before constructing per-policy verifiers; selects exactly one by repository, never by request revision or signer.
- `VerificationWorker<V>`: Generic verification orchestrator enforcing request policy revisions, allowed signers, and full evidence admission preconditions before delegating to inner verifier.
- `VerificationWorkerError`: Strongly typed failure reasons (`RepositoryDenied`, `PolicyRevisionMismatch`, `SignerDenied`, `RequiredEvidenceMissing`).
- `VerificationGrpcService`: Re-exported from `rustok-verification-transport` for gRPC listener composition.
- `MutualTlsListenerConfig`: Re-exported from `rustok-worker-transport` for strict mTLS-only socket binding.

## Wire Protocol & Operational Framing
- Communicates exclusively over mTLS with the control plane (`rustok-verification-transport`).
- Strict fail-closed verification: process arguments are passed directly via the shared native child owner without shell interpretation. The binary is an absolute digest-pinned executable validated at startup and before use.
- One configured monotonic request deadline spans every command and root alternative. Linux cooperative process-group observation is joined with bounded stdout (1 MiB signature, 16 MiB per attestation) before final reap. Cancellation or timeout requests forced stop; escaped descendants, host loss and external effects are not certified.
- Environment names are selected at startup via `RUSTOK_COSIGN_ENV_NAMES_JSON`; arbitrary flag overrides and ambient secrets are not passed. A private 0700 trust cache is taken out of the shared slot before launch and returned only after successful timely process settlement. Cache admission shares the deadline.

## Native server signature verification

`CosignNativeServerSignatureVerifier` implements the native signature port
with a distinct deployment-owned `NativeServerSignaturePolicy` (pinned
public key exported from KMS, pinned trusted root, exact registry/repository,
signer and policy identity, explicit log/timestamp requirements). Compose it
with `OciNativeServerSignatureBundleReader` and
`OciNativeServerPublicationVerifier`. It verifies only the exact
digest-addressed bundle referrer and domain-separated immutable OCI subject;
no signature tag or bundle-provided key selection. Re-read pinned material
and enforce the original deadline; run the digest-pinned Cosign executable
with bounded output, private files, and no ambient environment. Private
key-only operation is an explicit deployment choice, never a fallback.
The signature decision is not a full attestation or serving authorization.

## Minimum Contract Set

### Input DTOs/Commands
- `TrustVerificationRequest`: Carries `OciArtifactReference`, `trust_policy_revision`, `capability_policy_revision`, and optional `expected_alloy_workspace_provenance`.
- `VerificationPolicy`: Mounted as an array via `RUSTOK_VERIFICATION_POLICIES_JSON`; all repositories, roots and policy revisions are validated before any verifier is created. The canonical repository validator is shared with the publication signer through Modules.

### Domain Invariants
- **Digest Pinning**: The OCI artifact reference MUST contain a valid lowercase SHA-256 digest (`sha256:<64 hex>`) matching the attestation subject.
- **Fail-Closed Admission**: In-toto statements MUST match required predicate types (`https://slsa.dev/provenance/v1`, `https://cyclonedx.org/bom`).
- **Policy Revision Match**: The exact repository selects one policy; request revisions MUST match that policy. Unknown or duplicate repositories, stale revisions, denied evidence and unavailable verification never route to another trust class.
- **Explicit Trust Inputs**: Both policy revisions must be positive; allow-lists are canonical nonempty unique values. KMS/key references are supported KMS URIs or absolute protected public-key paths, never environment lookups or arbitrary HTTP URLs.
- **Signer Authorization**: The exact used root must still be valid at result admission; retiring-root expiry caps its original monotonic window even when signer identities overlap. Signature output must be a nonempty JSON array binding the same digest-pinned OCI manifest.
- **Transitive License Hygiene**: All declared CycloneDX component licenses, including nested components, MUST be members of `allowed_licenses`; malformed component and vulnerability collections are rejected.
- **Vulnerability Threshold**: No reported vulnerability rating may exceed `maximum_vulnerability_severity`.
- **Alloy Provenance Binding**: When `expected_alloy_workspace_provenance` is present, SLSA external parameters MUST match tenant ID, script ID, source revision, source digest, review digest, descriptor digest, and entrypoint.

### Events / Outbox Side Effects
- The verification worker is strictly stateless and emits no events or direct database mutations; it returns typed verification decisions and cryptographic evidence digests to the orchestrator.

### Errors / Failure Codes
- `TrustVerificationError::InvalidRequest`: Unknown repository, policy revision mismatch, unauthorized signer, or missing mandatory evidence.
- `TrustVerificationError::Unavailable`: Process timeout, failure to start Cosign, or missing/rejected trust root.

## Platform Capability Bindings
- `rustok-runtime`: Exact owned native-child lifecycle, digest verification and bounded command supervision.
- `rustok-worker-transport`: mTLS listener and bounded worker admission.
- `rustok-verification-transport`: Typed gRPC verification request and redacted response.

## Domain Collaborations
- `rustok-modules`: Owns the `TrustVerifier` port, exact artifact identity, policy revisions and durable admission decisions. The worker has no database or CAS write authority.

## Verification & Test Coverage
- Unit and contract tests verify SLSA fixture validation, CycloneDX license/vulnerability enforcement, Alloy workspace receipt binding, expiring trust root cutoff, malformed payload rejection, and Cargo/API documentation compliance.
