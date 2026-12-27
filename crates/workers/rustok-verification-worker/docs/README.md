# rustok-verification-worker documentation

The verification worker is an isolated operational process. It receives a
typed request from the module control plane, verifies Cosign/Sigstore evidence,
SLSA provenance, and CycloneDX SBOM policy through injected adapters, then
returns a redacted decision. The decision reports signature, provenance, SBOM,
license-policy, and vulnerability-policy outcomes independently; the owner
requires every outcome and binds them into the immutable admission fingerprint.
It never publishes CAS blobs, writes admission rows, executes module payloads,
or exposes trust credentials to the server.

## Contents

- [Configure the mTLS worker](#deployment-contract)
- [Mount Cosign registry and trust material](#cosign-child-environment-and-trust-material)
- [Choose explicit first-party private key trust](#explicit-first-party-private-key-trust)
- [Review verified execution boundaries](#rollout)
- [Run verification tests and the mounted rehearsal](#verification)

## Deployment contract

Pin the verifier and publisher to Cosign versions supporting the OCI
tag-based evidence layout. Both use an explicit format flag rather than the
Cosign default, which may select a bundle-only layout. This does not change
configured trust roots, offline mode, or transparency-log verification.

The worker reads `RUSTOK_VERIFICATION_POLICIES_JSON` as a JSON array of 1–32
complete repository-scoped policies and fails startup if an allow-list, trust
root, or routing selector is incomplete or ambiguous. The old singular
configuration is no longer read. Configure `RUSTOK_COSIGN_PROGRAM`
as an absolute non-symlink executable and `RUSTOK_COSIGN_PROGRAM_DIGEST` as
the lowercase SHA-256 digest of the pinned binary; the former PATH fallback is
removed. Startup fails if either is missing or invalid, or on a non-Linux
host. Each invocation rechecks the exact deployment binary before launch. It requires all of the following
listener variables; there is no plaintext fallback:

- `RUSTOK_VERIFICATION_LISTEN_ADDR`;
- `RUSTOK_VERIFICATION_SERVER_CERT_PEM`;
- `RUSTOK_VERIFICATION_SERVER_KEY_PEM`;
- `RUSTOK_VERIFICATION_CLIENT_CA_PEM`.

Optional bounded overrides are `RUSTOK_VERIFICATION_REQUEST_TIMEOUT_MS`,
`RUSTOK_VERIFICATION_ADMISSION_TIMEOUT_MS`,
`RUSTOK_VERIFICATION_CONCURRENCY_LIMIT`, and
`RUSTOK_VERIFICATION_MAX_MESSAGE_SIZE` (at most 1 MiB). The owner transport
must use `GrpcTrustVerifier::connect_with_tls` with its client identity, trust
root, and expected worker domain.

The same mTLS listener exposes `VerificationService/GetReadiness`. It returns
ready only after the process has loaded and validated its listener material and
typed verification routing table; an invalid or incomplete startup configuration exits
the process instead. Platform supervision must use this authenticated RPC (via
`GrpcTrustVerifier::check_readiness`) and process liveness, never a plaintext
health port.

Admission is process-wide across all mTLS connections. Verification waits only
for the bounded admission timeout before returning `RESOURCE_EXHAUSTED`, while
readiness remains callable without a permit. SIGTERM or Ctrl+C starts tonic
graceful shutdown. The listener timeout is also the concrete verifier's
single monotonic budget for the entire request (not a fresh timeout per root,
identity or command). Signature stdout is bounded to 1 MiB and each
attestation stdout to 16 MiB before accumulation; stdin and stderr are
discarded. The shared `rustok-runtime` child owner retains the original
Linux group while joining bounded stdout and non-reaping exit observation,
then final reap. A late exit, malformed/oversized output, signal termination,
or unconfirmed settlement cannot certify evidence. Timeouts and cancellation
request forced stop and independent reap; process groups do not establish
escaped-descendant, host-loss or remote-effect quiescence.

Only ordinary candidate rejection permits another configured signer/root
within the already-selected policy under the original deadline. There is no
retry under a different repository route, even for an unavailable worker. The retiring root's exact exclusive Unix
expiry is resampled at admission and caps its monotonic deadline; the window
is checked through command execution, evidence validation, and final decision
construction. Signer identity overlap does not substitute the active root
for an expired retiring-root verification. The digest-pinned request is
validated before subprocess execution; `--` terminates flags before the
artifact argument. A zero-status Cosign signature must contain a nonempty
JSON signature array whose signed manifest digests match the exact requested
OCI manifest. The exact SLSA v1 and CycloneDX predicate types are required;
known in-toto Statement/v1 and Statement/v0.1 envelopes are accepted. CycloneDX checks include
nested component licenses and reject malformed component or vulnerability
collections instead of interpreting them as empty. This validates reported
evidence, not vulnerability-scanner completeness.

### Cosign child environment and trust material

Cosign no longer inherits the worker environment or working directory.
Configure `RUSTOK_COSIGN_ENV_NAMES_JSON` as a JSON array of **names**, not
credential values; omission means an empty imported environment. Values are
resolved once at startup from deployment-owned environment variables. For
example, for a read-only Docker configuration and a private registry CA:

```sh
RUSTOK_COSIGN_ENV_NAMES_JSON='["DOCKER_CONFIG","SSL_CERT_FILE"]'
DOCKER_CONFIG=/run/verification/docker
SSL_CERT_FILE=/run/verification/registry-ca.pem
```

The supported names are the explicit allow-list in
[`cosign_environment.rs`](../src/cosign_environment.rs): Docker credentials
and helper PATH; TLS CA paths and HTTP(S) proxies; selected AWS, Google,
Azure and Vault credential/workload inputs; and the explicit Sigstore
Fulcio/Rekor/CT trust-file paths. Unknown or repeated names, absent/empty
values, relative mounted paths and relative/empty search-path components
fail startup. Do not pass worker listener credentials, arbitrary Cosign
flag variables, alternate evidence repository selectors, dynamic-loader
settings, HOME, TUF_ROOT or cache overrides. A private registry must mount
its scoped read-only Docker configuration and explicitly select
`DOCKER_CONFIG`; helper binaries, if needed, require an absolute trusted
`PATH`. Explicit Vault and Azure provider authorities require HTTPS; TLS bypass
variables are not accepted. A private KMS/provider must explicitly select its needed supported
inputs and use a read-only verification identity. Default provider metadata
identity and read-only mounted files are controlled by the deployment, not
isolated by environment clearing. Protect all imported configuration and
trust files against module writes; rotate the policy revision when changing
effective trust. Restart the worker to import changed environment values.

Each policy owns an independent verifier and private HOME/TUF cache slot;
cache generations are not shared across routes. Each command receives the
same route-private cache generation only after
the prior command has settled successfully inside its original deadline.
The verifier creates a 0700 directory under its writable /tmp mount, uses
it for HOME, current directory and TMPDIR, and explicitly sets TUF_ROOT
under it. The cache lock itself waits under the request/root deadline.
Cancellation, rejection, timeout, or unconfirmed settlement discards the
generation before other commands can acquire it; tempfile cleanup is
best-effort and does not establish escaped-child termination. An abandoned
directory is never intentionally reused. Cold cache initialization may
require access to the trusted Sigstore TUF service even when Cosign uses
offline transparency evidence. Ambient pre-initialized HOME/TUF caches are
no longer consumed. Air-gapped TUF bootstrap and real registry/provider or
custom trust configurations need separate deployment verification; do not
weaken verification to work around missing trust material.

Policy revisions must be positive; allow-list inputs must be non-empty,
trimmed, unique, and free of control characters. KMS/key trust references
must be explicit supported KMS URIs (`awskms://`, `azurekms://`,
`gcpkms://`, `hashivault://`) or absolute mounted public-key files. Relative,
environment-indirected and arbitrary HTTP key URLs no longer qualify.
The mounted public-key file and KMS key identity must remain protected;
use immutable key references rather than silently retargeting aliases.
No new credential broker or signing authority is introduced.

### Explicit first-party private key trust

Use `kind: "private_kms_key"` only for dedicated private repositories whose
first-party release key is an explicitly approved trust root. This is distinct
from `kms_key` and `keyless_sigstore`: those modes retain normal Cosign
transparency verification (bundled where required). The private mode accepts
only exact registry/repository pairs, with no wildcard or prefix matching.
Every policy, including a Marketplace transparency policy, declares its
repositories at the policy level. The enclosing array is the single mounted
routing table. The request cannot choose a route by revision, signer or trust
mode. Overlapping repositories, empty policies, ambiguous registry strings
(bare names, mixed case, default-port or Docker Hub aliases), and Docker Hub
shorthand repository names fail validation. The shared Modules-owned canonical
repository validator is also used by the publication signer; dot segments and
invalid Distribution path separators cannot select trust. Unknown repositories and stale
policy revisions fail before subprocess execution. Assign the same physical
repository to only one trust class; deployment operators must not configure
DNS or proxy aliases that map it to a different class.

Example complete configuration (replace the example deployment identities
and policy revisions with reviewed facts):

```json
[
  {
    "repositories": [{"registry": "private.example", "repository": "first-party/modules"}],
    "trust_policy_revision": 3,
    "capability_policy_revision": 5,
    "trust_root": {"active": {"kind": "private_kms_key", "key_reference": "/run/trust/first-party.pub", "signer_identity": "first-party-release"}},
    "allowed_builders": ["https://builder.example/private"],
    "allowed_source_repositories": ["https://source.example/first-party"],
    "allowed_source_refs": ["refs/heads/main"],
    "allowed_build_types": ["https://rustok.dev/build/wasm/v1"],
    "allowed_licenses": ["MIT"],
    "allowed_cyclonedx_spec_versions": ["1.6"],
    "maximum_vulnerability_severity": "medium"
  },
  {
    "repositories": [{"registry": "marketplace.example", "repository": "reviewed/modules"}],
    "trust_policy_revision": 3,
    "capability_policy_revision": 5,
    "trust_root": {"active": {"kind": "keyless_sigstore", "allowed_signer_identities": ["release@publisher.example"], "allowed_oidc_issuers": ["https://issuer.example"], "require_transparency_bundle": true}},
    "allowed_builders": ["https://builder.example/marketplace"],
    "allowed_source_repositories": ["https://source.example/marketplace"],
    "allowed_source_refs": ["refs/heads/main"],
    "allowed_build_types": ["https://rustok.dev/build/wasm/v1"],
    "allowed_licenses": ["MIT", "Apache-2.0"],
    "allowed_cyclonedx_spec_versions": ["1.6"],
    "maximum_vulnerability_severity": "medium"
  }
]
```

With the pinned Cosign 3.x legacy OCI verification path, private key-only
mode explicitly sets `--rekor-threshold=0`. It does not disable TLS,
signature verification, digest binding, SLSA provenance or CycloneDX SBOM
policy. It must not be selected for third-party Marketplace artifacts.
Active and retiring roots within one policy cannot mix private key-only and
transparency modes. Repository scope belongs to the selected policy and is
shared by its active and retiring roots: removing a repository removes both
paths; split routes when different repositories need different rotation
windows. The application's current shared deployment revision must agree
with each repository it admits. Mounting multiple trust policies does not
create multiple OS/IAM identities: use independently deployed workers when
provider credential isolation is required. Real private KMS/provider IAM
and operator trust approval remain deployment responsibilities.

Cosign constructs the signed in-toto statement itself. Cosign 3.1.7 legacy OCI
attestation output uses the `Statement/v0.1` envelope even for the exact
`https://slsa.dev/provenance/v1` predicate. The verifier accepts only known
`Statement/v1` and `Statement/v0.1` envelopes and continues enforcing the
exact predicate URI, subject manifest SHA-256, provenance and SBOM policies.
The build-publication input contract remains SLSA v1.

Transport preserves invalid-request/policy rejection as `FAILED_PRECONDITION`
(or malformed request framing as `INVALID_ARGUMENT`), and infrastructure
unavailability as `UNAVAILABLE`. Both sides return category-safe diagnostics;
do not upgrade the client separately from an older server that collapsed all
failures into `FAILED_PRECONDITION`.

## Rollout

1. Complete: typed tonic gRPC client/server adapters in
   `rustok-verification-transport`.
2. Complete: fail-closed `ModuleInstaller` wiring before CAS publication and
   atomic persistence of the redacted verification decision.
3. Complete: the worker starts a tonic listener and executes only fixed Cosign
   verification commands. It requires a complete allow-list policy, validates
   the signed in-toto subject digest, SLSA builder/build type/source/ref, and
   CycloneDX JSON version plus every declared component license and vulnerability
   rating. When configured, Cosign uses offline verification to require bundled
   transparency evidence.
4. Complete: the listener requires server certificate, private key, and client
   CA material. It refuses plaintext startup, requires mutually authenticated
   TLS, and bounds per-connection concurrency, request duration, and protobuf
   message size through mounted deployment configuration.
5. Complete: exact repository routes select one mounted policy with one active trust root and may name one
   explicitly retiring root with a hard `retire_after_unix_seconds` deadline.
   Both roots use their own keyless-Sigstore identity/OIDC allow-lists or KMS
   key reference and signer identity, including explicitly scoped private
   key-only roots. A retiring root is ignored at and after its deadline;
   private key-only and transparency roots cannot overlap.
6. Complete: fixture-backed tests cover accepted SLSA/CycloneDX statements;
   exact subject, builder, build type, source, and ref binding; required SBOM
   schema, component-license, and vulnerability-rating fields; denied license
   and severity policy; malformed or empty Cosign envelopes; and keyless/KMS
   policy cases. Owner fixtures separately prove that omitted license or
   vulnerability outcomes reject admission and change its evidence fingerprint.
7. Complete: the worker exposes a mTLS-protected gRPC readiness RPC on the
   verification listener. It becomes available only after fail-closed startup
   validation; no unauthenticated operational endpoint is bound.

## Verification

Run the isolated policy, parser, process lifetime and transport-contract
regressions without exercising unrelated workspace packages:

```sh
cargo test -p rustok-verification-worker --lib
```

The opt-in mounted rehearsal requires an HTTPS Distribution registry, pinned
Cosign 3.x, PostgreSQL (with its matching share directory), the actual pull
and verification worker executables, OpenSSL and disposable loopback ports.
It starts after publication: catalog read facts are isolated in a temporary
database session, while the application admission service, owner database,
CAS, permissions and outbox remain real. No production registry or key is
used. Run from the repository root:

```sh
cargo build -p rustok-verification-worker --bin rustok-verification-worker
cargo build -p rustok-registry-validation-worker --bin rustok-registry-pull-worker
python3 scripts/verify/run-signed-private-admission-fixture.py \
  --registry /path/to/docker-registry --cosign /path/to/cosign \
  --pull-worker target/debug/rustok-registry-pull-worker \
  --verification-worker target/debug/rustok-verification-worker \
  --pg-bindir /path/to/postgresql/bin --pg-sharedir /path/to/postgresql/share
```

The separate [live KMS publication fixture](../../../../scripts/verify/run-kms-publication-fixture.py)
starts before publication. It independently checks a real publisher's signed
manifest and both attestations against the non-exportable Vault Transit key's
public key; ordinary transparency verification rejects that key-only evidence.
The fixture exercises the actual publisher and verifier adapters over TLS
Registry/KMS, not production provider IAM or a public transparency log.

For a verifier-only rehearsal (no server compilation), build the worker
and invoke the same script with `--verification-only`. Pass the executable
produced by `cargo test -p rustok-verification-worker --test routing_live --no-run`
using `--test-binary` when reusing an already-built test binary.
It verifies the private repository, a separately routed transparency
repository with missing transparency evidence, an unconfigured repository,
stale revisions, invalid evidence and worker loss over actual mTLS.
Private admission continues to succeed after all denied cases. The
transparent-route local-key artifact must remain denied, not fall back to
the private signing key. Unit tests separately prove successful transparent
routing using controlled Cosign output and check flags, policy revisions,
license constraints and isolated homes.

The explicit local-key fixture is not a live provider KMS, successful
Marketplace public transparency-log, IAM, or production rollout
certification.
