# rustok-registry-validation-worker

This executable is the independent process boundary for durable, origin-aware
registry artifact validation. It polls and conditionally claims owner-managed
validation jobs, reads only the claimed artifact object, verifies its size and
SHA-256, runs the owner-selected validation contract, and persists a typed terminal
result through `rustok-modules`. Artifact reads use the bounded worker retry
policy; after its final failed attempt, the worker persists the failed terminal
result and treats that delivery as complete rather than retrying an already
settled job in the host loop.

Platform-built and external-prebuilt artifacts use the metadata publish-bundle
contract, but an external bundle must also pin the exact OCI registry,
repository, manifest digest, payload digest and finalized descriptor digest.
The attachment SHA-256 is never an executable identity. Alloy-authored artifacts use the bounded canonical Rhai workspace
contract; their exact checksum is later required to match the reviewed source
revision before owner staging and final promotion.

After an Alloy workspace passes its delivery contract, the worker reloads the
immutable owner stage instead of consulting Alloy storage again. It
re-canonicalizes the workspace, checks the receipt-bound descriptor and declared
capabilities, derives deterministic CycloneDX and SLSA evidence from owner facts,
publishes one digest-pinned OCI manifest, signs it with Cosign, creates the
required signed CycloneDX and SLSA attestations, and resolves immutable
signature manifest by digest. It then fetches the
published package through a fresh short-lived credential lease and asks the
isolated verifier to require the exact request, tenant/script, revision, source,
review, descriptor, and entrypoint SLSA binding. Only a successful independent
decision records the digest of its verified evidence output and platform
admission. This route deliberately has no
build-service-attestation write, so a reviewed Rhai workspace cannot claim an
isolated WASM build it did not run.

For platform-built publication, the worker also owns production evidence
composition. It reloads the exact completed build and current publication stage
through `rustok-modules`, obtains a short-lived registry credential lease from a
deployment-owned broker, fetches and revalidates the digest-pinned OCI package,
and calls the isolated trust verifier through readiness-gated mTLS. Only then
does it record the immutable build-service attestation and platform-admission
contract through owner operations. Registry credentials and trust roots are not
exposed to the server, Alloy, MCP, AI, or module runtime. The shared publication broker and Cosign require Linux process-group observation; the lease is bounded by the original monotonic ceiling and exact wire expiry. Interrupted signers cannot reuse an old trust-cache generation. These local observations do not prove external OCI/KMS quiescence.

For external-prebuilt publication, the worker reloads the current owner-reviewed
OCI identity and compares it to the attached metadata before any pull. The
separate mTLS pull worker uses its own repository-scoped pull-only credential
broker; the registry-validation worker neither obtains external publication
credentials nor signs the package. The separate verifier checks the exact
executable, descriptor, signature, provenance, SBOM, license and vulnerability
policy. The verified provenance reference/digest must equal the immutable
quarantine-stage review, at precisely the selected trust/capability policy
revisions. Only a current validation claim can commit that platform admission.
No build-service attestation is created. Missing source evidence or a legacy
metadata-only stage cannot authorize a new validation job or publication.

It has no HTTP server dependency and does not use a server-local background
task. Configure `RUSTOK_INSTANCE_ROOT`, its database connection, storage driver
JSON, worker ID, and polling delay through the
`RUSTOK_REGISTRY_VALIDATION_*` environment variables. The local driver always
uses `rustok-runtime::InstanceLayout::storage()` at
`<instance-root>/storage`; its JSON does not select another physical root.

Production platform-build evidence additionally requires:

- `RUSTOK_REGISTRY_VALIDATION_VERIFICATION_ENDPOINT`;
- the `RUSTOK_REGISTRY_VALIDATION_VERIFICATION_*` mTLS identity and trust files;
- instance-relative `RUSTOK_REGISTRY_VALIDATION_REGISTRY_CREDENTIAL_BROKER` and its pinned
  `RUSTOK_REGISTRY_VALIDATION_REGISTRY_CREDENTIAL_BROKER_DIGEST`;
- `RUSTOK_REGISTRY_VALIDATION_REGISTRY_ID`;
- `RUSTOK_REGISTRY_VALIDATION_TRUST_POLICY_REVISION` and
  `RUSTOK_REGISTRY_VALIDATION_CAPABILITY_POLICY_REVISION`;
- `RUSTOK_REGISTRY_VALIDATION_BUILD_SERVICE_ISSUER_IDENTITY` and
  `RUSTOK_REGISTRY_VALIDATION_BUILD_SERVICE_POLICY_REVISION`.

External-prebuilt publication is disabled unless all of the following are
configured (partial configuration fails startup):

- `RUSTOK_REGISTRY_VALIDATION_EXTERNAL_REGISTRY`,
  `RUSTOK_REGISTRY_VALIDATION_EXTERNAL_REPOSITORY` (one exact allowed target,
  distinct from the Alloy signing target);
- `RUSTOK_REGISTRY_VALIDATION_EXTERNAL_REGISTRY_ID`,
  `RUSTOK_REGISTRY_VALIDATION_EXTERNAL_TRUST_POLICY_REVISION` and
  `RUSTOK_REGISTRY_VALIDATION_EXTERNAL_CAPABILITY_POLICY_REVISION`;
- `RUSTOK_REGISTRY_VALIDATION_EXTERNAL_PULL_ENDPOINT` and
  `RUSTOK_REGISTRY_VALIDATION_EXTERNAL_PULL_CLIENT_CERT_PEM`,
  `RUSTOK_REGISTRY_VALIDATION_EXTERNAL_PULL_CLIENT_KEY_PEM`,
  `RUSTOK_REGISTRY_VALIDATION_EXTERNAL_PULL_SERVER_CA_PEM`,
  `RUSTOK_REGISTRY_VALIDATION_EXTERNAL_PULL_SERVER_DOMAIN`.
  Configure the independent [pull worker](#isolated-initial-admission-pull-worker)
  to authorize this client's fingerprint for the exact external repository;
  the independent verifier must also select the exact external policy.

Alloy OCI publication additionally requires:

- `RUSTOK_REGISTRY_VALIDATION_ALLOY_PUBLICATION_REGISTRY` and
  `RUSTOK_REGISTRY_VALIDATION_ALLOY_PUBLICATION_REPOSITORY`;
- instance-relative `RUSTOK_REGISTRY_VALIDATION_COSIGN_PROGRAM`, its pinned
  `RUSTOK_REGISTRY_VALIDATION_COSIGN_PROGRAM_DIGEST`, and
  `RUSTOK_REGISTRY_VALIDATION_COSIGN_KEY_REFERENCE`;
- `RUSTOK_REGISTRY_VALIDATION_COSIGN_SIGNING_MODE` (`transparency_required`
  or `private_key_only`, required), plus optional absolute protected
  `RUSTOK_REGISTRY_VALIDATION_COSIGN_SIGNING_ENV_FILE`.

The shared signer binds this exact configured repository and explicit mode
before a publication lease or registry write. Use a dedicated first-party
route for key-only signing; the independent verifier does not fall back.
Provider and CA inputs follow the [shared signer contract](../../utils/rustok-build-publication/docs/README.md), never Alloy or build request data.

The selected verifier policy must allow the Alloy publication builder
`https://rustok.dev/registry-validation-worker`, build type
`https://rustok.dev/build/rhai-workspace/v1`, source URI
`https://rustok.dev/alloy/reviewed-workspace`, and source ref
`owner-receipted`; those static values are checked together with the owner-bound
SLSA fields, not accepted from worker configuration.

The publication-evidence worker carries the exact reviewed request revision
from its claimed validation job into platform, external and Alloy verification. The
producer pins the selected committed stage through all external IO and returns
the settled owner revision; the job finalizer uses that receipt, not a fresh
status lookup or the pre-evidence revision. If admission fails after the build
fact commits, only that fact's settled revision can be used to report failure.

The worker carries the single owner-issued claim token through artifact retry,
platform/external/Alloy evidence writes and result settlement. The owner checks the
principal, reviewed revision and fixed database-clock 15-minute deadline
under the request/job lock; late work cannot record evidence or settle the
request. The deadline does not itself interrupt an external IO operation.
Only current contiguous evidence revisions attributed to that exact job can
advance its reviewed revision. Terminal replay is exact and read-only.

If an external-prebuilt job dies after its admission transaction commits but
before the result transaction, the admission is immutable history, not a
replacement claim's pass witness. Poll while the original lease is live. After
expiry, the owner reports `stage_external_prebuilt`: a platform module manager
must re-review the same metadata/OCI identity and create a fresh stage using
the latest request revision. The request then exposes `trigger_validation`.
A new enqueue retires the expired job and issues a new validation claim; the
replacement worker pulls and independently verifies the already published
artifact, with no publication credentials or KMS operations. Only the new
stage's admission may settle the new claim. A successful result still requires
separate marketplace approval before release publication.


## Known Limitations / Pending Implementation

Production provider IAM, public transparency and actual fleet rollout remain
separate from local signer/registry verification. The shared publisher may
leave a digest-pinned artifact or partial evidence when signing fails; only
independent verification and owner-receipted settlement can admit a release.
The default live KMS fixture exercises the shared publisher and verifier but
not the durable writer. Its `--owner-publication` mode additionally uses the
real linked Core migration inventory on disposable PostgreSQL 17.12, a separate
registry-validation-worker and mTLS verification-worker, HTTPS Distribution
2.8.3, Cosign 3.1.7 and TLS Vault Transit 1.20.4. The owner creates the request,
uploads bytes, stages reviewed source, records author signature evidence,
enqueues validation and publishes only after independent admission and a separate
marketplace approval. The fixture supplies the trusted Alloy review fact, runs
the actual zero-grant Rhai smoke and verifies a separate local Ed25519 author
signature; it does not execute the Alloy review service or production author PKI.
It uses no SQL-seeded governance or catalog rows. Exact replays, prohibited
self-approval, unauthorized retry, remote KMS sign denial and explicit authorized
retry are exercised, including a reopened owner connection and digest-pinned OCI
readback. The owner-publication fixture now publishes two distinct versions of
one module under the same namespace owner. It then consumes those exact catalog
contracts through the independent mTLS pull worker and verifier, durable CAS,
RBAC permission registration, local Rhai readiness and governed selection
owner. It checks a distinct first activation, convergence, second activation
against the retained predecessor, denied rollback policy and exact authorized
rollback/replay. The tenant/operator and deployment policy adapters are
fixture-only; they do not replace tenant/session authorization in the server.
On base `3faa18da` the linked Core fixture passed in 39 seconds: two pull-only
leases for installation, no further pulls on replay, activation or rollback,
five publication-broker leases (including the denied signing attempt) and six
successful remote Transit signature/attestation responses from publication
alone. The capability-free readiness receipts carried the exact distinct Rhai
output digests for versions 1.0.0 and 2.0.0, and one transactional rollback
restored the first installation. No catalog rows were seeded.
The local registry credentials are separate but do not establish production
repository ACLs, transparency-log availability or full platform-built publication.

To reproduce from the repository root on a disposable Linux host with the
pinned external tools and PostgreSQL binaries/share directory:

```sh
cargo build --locked --no-default-features -p rustok-migrations \
  --features rustok-migrations/composition-base \
  -p rustok-registry-validation-worker -p rustok-verification-worker \
  --bin rustok-migrate --bin rustok-registry-validation-worker --bin rustok-registry-pull-worker \
  --bin rustok-verification-worker
python3 scripts/verify/run-kms-publication-fixture.py \
  /path/to/docker-registry /path/to/cosign /path/to/vault \
  --owner-publication --owner-worker target/debug/rustok-registry-validation-worker \
  --pull-worker target/debug/rustok-registry-pull-worker \
  --verification-worker target/debug/rustok-verification-worker \
  --migrate target/debug/rustok-migrate --pg-bindir /path/to/postgres/bin \
  --pg-sharedir /path/to/postgres/share
```

The runner compiles the ignored owner test before issuing disposable credentials
or accepts its exact executable via `--owner-test-binary`. It never uses a
production provider identity.

The runner's opt-in `--platform-publication` mode uses the same disposable
PostgreSQL, HTTPS OCI, Vault Transit and mTLS boundaries, plus the actual
module-build-worker. It generates two versions (1.0.0 and 2.0.0) of the
same canonical Rust template, verifies one unpublished SDK package candidate
and each exact locked archive closure, then submits the source archives and
real durable build requests. A test-only local
supervisor copies the worker-verified cold seed and runs pinned Cargo format,
check, Clippy, host contract test, WASI compilation, actual Wasmtime scenario
(including one brokered event call), metadata and RustSec advisory scan.
The worker independently inspects WIT/component, SBOM and SLSA before KMS
publication. A read-only Vault token denies signing; the terminal failed build
cannot stage a release. A new successful request intentionally loses its remote
reply and recovers the exact worker receipt without a second launch/signature.
For each version the owner records exactly two queue and two completion events. An independent
verifier with a denied builder policy rejects the signed artifact, leaving no
build-service or platform-admission evidence; an authorized owner retry under
the reviewed policy passes. Author signature and separate marketplace approval
are still required. The reopened PostgreSQL catalog sees two exact releases
and six typed evidence references per release. Four immutable OCI manifests
independently match their digests, and Vault audits six successful remote
signing responses. Four distinct worker launches and eight publication/read
leases prove recovery does not redispatch or sign again.

Reproduce the platform path with the independently checksum-verified
`wasm-tools` 1.263.0 and `cargo-audit` 0.23.0, a fresh local RustSec advisory-db
checkout, real Rust 1.100.1 executables and the installed wasm32-wasip2 target:

```sh
cargo package --locked --no-verify -p rustok-module-sdk
cargo build --locked --no-default-features -p rustok-migrations \
  --features rustok-migrations/composition-base \
  -p rustok-module-build-worker -p rustok-registry-validation-worker \
  -p rustok-verification-worker --bin rustok-migrate \
  --bin rustok-module-build-worker --bin rustok-registry-validation-worker \
  --bin rustok-registry-pull-worker --bin rustok-verification-worker
python3 scripts/verify/run-kms-publication-fixture.py \
  /path/to/docker-registry /path/to/cosign /path/to/vault \
  --platform-publication --owner-worker target/debug/rustok-registry-validation-worker \
  --pull-worker target/debug/rustok-registry-pull-worker \
  --verification-worker target/debug/rustok-verification-worker \
  --build-worker target/debug/rustok-module-build-worker \
  --migrate target/debug/rustok-migrate --pg-bindir /path/to/postgres/bin \
  --pg-sharedir /path/to/postgres/share --cargo /path/to/1.100.1/bin/cargo \
  --rustc /path/to/1.100.1/bin/rustc --wasm-tools /path/to/wasm-tools \
  --cargo-audit /path/to/cargo-audit --advisory-db /path/to/advisory-db \
  --sdk-package target/package/rustok-module-sdk-0.1.0.crate
```

The runner selects `platform-publication-fixture` to compile the ignored
integration test with Wasmtime; ordinary registry worker tests do not need that
feature. The fixture uses locally materialized, checksum-bound archives and an
unpublished SDK candidate, not a verified crates.io SDK release. Its RustSec
scan is against the supplied snapshot and does not assert live yanking status.
The local supervisor/attestation is fixture-only, not gVisor/Kata isolation,
production broker delivery, repository IAM, author PKI or public transparency
evidence. The actual owner commands and Outbox events are exercised without
starting a real Iggy subscription or server authorization transport.


## External-prebuilt mounted fixture

The runner's opt-in `--external-publication` mode prepares and compiles the
external author's WASI component before creating any registry, KMS or owner
state. It is separate from the platform build path: the actual independent
publisher creates the signed OCI artifact, the operator pins its verified
provenance and identity, and the registry worker obtains its executable only
through the separate mTLS pull worker. The runner checks that validation never
uses the publication broker or the signer, and checks owner rejection/retry
and independent marketplace approval against a fresh migrated PostgreSQL
catalog. The external scenario also injects a failed terminal transaction after
admission, kills the validation process, advances only the test claim's age
and restores its database guard, then runs the real replacement worker after
operator restage. The mounted run on `5b68f389` observed one publication and
three pull-only leases (denied, interrupted, recovered), exactly three remote
KMS responses from the independent author alone, and one catalog release
bound to the newly admitted stage. No platform build request was created.
The age advance is fixture-only; it is not a physical fifteen-minute wait.

Use the same verified SDK candidate, pinned tools and RustSec snapshot as the
platform fixture. Build the additional pull executable and select the external
mode (without a build-worker or local build supervisor):

```sh
cargo build --locked -p rustok-registry-validation-worker --bin rustok-registry-pull-worker
python3 scripts/verify/run-kms-publication-fixture.py \
  /path/to/docker-registry /path/to/cosign /path/to/vault \
  --external-publication --owner-worker target/debug/rustok-registry-validation-worker \
  --pull-worker target/debug/rustok-registry-pull-worker \
  --verification-worker target/debug/rustok-verification-worker \
  --migrate target/debug/rustok-migrate --pg-bindir /path/to/postgres/bin \
  --pg-sharedir /path/to/postgres/share --cargo /path/to/1.100.1/bin/cargo \
  --rustc /path/to/1.100.1/bin/rustc --wasm-tools /path/to/wasm-tools \
  --cargo-audit /path/to/cargo-audit --advisory-db /path/to/advisory-db \
  --sdk-package target/package/rustok-module-sdk-0.1.0.crate
```

Both WASM fixture modes extend each generated version with a fixture-author
capability-free activation-smoke binding before compilation and signing; the
original brokered build-test command remains intact. The same author and
namespace are used across versions, a foreign publication request is denied,
and the second publication requires no host namespace-bootstrap privilege.
Each failed publication leaves the previously published catalog intact. After marketplace
publication the same tenant admission and governed-transition fixture used by
Alloy opens the actual PostgreSQL catalog, downloads the exact component from
the independently authenticated pull worker, verifies it, saves it in durable
CAS, registers RBAC permissions, and executes the capability-free binding
through the local Wasmtime executor. It verifies initial admission and
activation replay, rejects foreign receipt replay, explicitly finalizes the
first activation and checks version-specific smoke receipts for the successor
and the exact retained predecessor. A denied rollback preserves the successor;
an authorized rollback and exact replay restore the original installation ID.
Each origin adds exactly two pull-only installation leases, with no additional
publication or KMS signing. External-prebuilt repeats its three validation
pulls per release, with eight total pulls including installation and two
author-only publication leases. Production executor placement remains
additional work.

To exercise the same real published catalog through server tenant resolution,
bearer sessions, RBAC, REST and GraphQL, build the actual Core server test
binary and pass its exact path to either WASM fixture invocation above:

```sh
cargo test --locked -p rustok-server --no-default-features --lib --no-run
# Append --server-test-binary /path/to/the/exact/rustok_server-test-executable
# to either --platform-publication or --external-publication invocation.
```

This mode replaces only the standalone test-host lifecycle consumer. The
publication runner does not preinstall artifacts or create its synthetic native
snapshot; the server initializes the reviewed Core composition from
`modules.browser-smoke.toml`. Actual session-backed HTTP admission and GraphQL
governed upgrade/rollback execute through the production server owner and
readiness composition, adding exactly two independent pull leases. The runner
starts the debug server test with its production-default 8 MiB thread stack.
It does not pass publisher credentials or signer configuration to that consumer.
See the [server admission evidence](../../../apps/server/docs/README.md#tenant-initial-artifact-admission-2026-12-25).
The same server fixture also accepts `--owner-publication --server-test-binary`
for Alloy, but only with a separately deployed disposable protocol-revision-2
Rhai worker under its real gVisor/Kata profile. Append the following options to
the owner-publication command above (provide the reviewed values from that
deployment, not invented fixture attestations):

```sh
--server-test-binary /path/to/exact/rustok_server-test-executable \
--sandbox-worker-endpoint https://worker.example:8443 \
--sandbox-worker-domain worker.example \
--sandbox-worker-client-cert /path/to/disposable/client.pem \
--sandbox-worker-client-key /path/to/disposable/client.key \
--sandbox-worker-server-ca /path/to/disposable/server-ca.pem \
--sandbox-worker-runtime gvisor \
--sandbox-worker-image-digest "$REVIEWED_IMAGE_DIGEST" \
--sandbox-worker-binary-digest "$REVIEWED_BINARY_DIGEST" \
--sandbox-worker-attestation-digest "$REVIEWED_ATTESTATION_DIGEST"
```

The three digests are canonical lowercase `sha256:<64 hex>` values for the
deployed worker image, executable and exact mounted isolation-attestation
bytes. Use a directly reachable gRPC worker endpoint, not an HTTP virtual-host
router that requires an external :authority. The real worker's attested
envelope must fit the governed smoke request (5 seconds, 64 MiB memory,
1 MiB output and one concurrent execution). The runner rejects partial or
ambient worker configuration, validates the actual test binary's selected
test names and runs its mTLS identity preflight before publishing anything.
Alloy owner-side installation is skipped only in this explicit server mode.
The same server test checks exact per-version pool/generation, release,
payload, binding and smoke-output receipts for candidate and predecessor.
A transparent loopback TCP relay closes this fixture's own authenticated
stream and blocks connections before the upgrade, then restores connectivity.
TLS remains end to end; neither worker supervision nor other clients are
interrupted. The successor must remain inactive with no readiness receipts
until the exact staged operation resumes. Two pulls, no extra KMS signatures,
JWT/RBAC denial and rollback/replay checks remain shared with the WASM modes.
No production worker identity or registry signing credential is generated for
this external fixture. A real external Alloy ingress run and deployed
gVisor/Kata enforcement remain unverified until run on that stand.
The fixture supplies only host authority/policy and a local default-deny
Events route for the declared command, not a production capability grant.

The source lineage and quarantine are explicit trusted operator review facts;
the fixture independently verifies the reviewed provenance hash and reference,
not a production author identity or a reproducible-build service. A local
authenticated Distribution fixture does not prove production repository IAM,
public transparency, or external provider access.

## Isolated initial-admission pull worker

This package also builds the independent binary
`rustok-registry-pull-worker`. Unlike the validation queue process, it
opens no database or CAS and has no signing or publication path. Run it as a
separate identity, with its own deployment-pinned **pull-only** broker program
and network policy allowing only its reviewed registries. Do not mount the
validation/build publisher's credentials or Cosign key. It serves only the
digest-pinned streaming fetch RPC in `rustok-verification-transport`.

Required deployment configuration:

- `RUSTOK_INSTANCE_ROOT` and instance-relative
  `RUSTOK_REGISTRY_PULL_CREDENTIAL_BROKER`; its exact executable SHA-256 in
  `RUSTOK_REGISTRY_PULL_CREDENTIAL_BROKER_DIGEST`.
- `RUSTOK_REGISTRY_PULL_LISTEN_ADDR`, `RUSTOK_REGISTRY_PULL_SERVER_CERT_PEM`,
  `RUSTOK_REGISTRY_PULL_SERVER_KEY_PEM`, `RUSTOK_REGISTRY_PULL_CLIENT_CA_PEM`.
- `RUSTOK_REGISTRY_PULL_MAX_MESSAGE_SIZE=524288`,
  `RUSTOK_REGISTRY_PULL_CONCURRENCY_LIMIT` between 1 and 8 (2 recommended),
  `RUSTOK_REGISTRY_PULL_REQUEST_TIMEOUT_MS=360000` recommended;
  the absolute fetch/stream deadline is at most 360 seconds.
- `RUSTOK_REGISTRY_PULL_PEER_POLICY_JSON`: bounded JSON array such as
  `[{"peer_fingerprint":"sha256:<64 lowercase hex>","repositories":[{"registry":"registry.example","repository":"rustok/modules"}]}]`.
  Fingerprints are SHA-256 of each approved verified leaf certificate's DER.
  A trusted CA alone does not authorize a caller; no wildcard or prefix
  matches, duplicate peers or duplicate repository pairs. Rotate a leaf
  through a reviewed policy update and worker restart.
- Mount the registry TLS CA through the worker's verified native trust
  configuration, not by disabling TLS. The OCI client retains its strict
  HTTPS, redirect, credential-origin, proxy, and bounded transfer policy.

A fresh call requests the distinct `rustok.registry_credential.pull.request`
contract and accepts only `rustok.registry_credential.pull.response` for the
same registry/repository and current bounded expiry. The deployment issuer
must enforce repository pull-only access in the actual registry policy (the
contract is not proof of a remote IAM grant). The client is created for one
operation, not cached. The worker checks lifetime before and after OCI I/O.
Credentials are neither in RPC fields nor returned in error details. The
worker streams verified package bytes in at-most-64-KiB chunks and holds its
global admission permit through stream termination; the owner independently
checks reference, declared size, canonical descriptor, media type, digest,
completion and EOF in its own private staging file.

A disposable mounted rehearsal is available:
`python3 tests/support/run_private_registry_pull_fixture.py /path/to/docker-registry`
(from this package, with Cargo on PATH). It starts real Distribution on
loopback, creates a temporary CA and private registry auth, publishes a
multi-frame digest-pinned package, builds the actual worker binary, and runs
the ignored integration test. Verified 2026-12-26 against Distribution
2.8.3: authorized multi-chunk digest pull passed; unauthorized leaf and
repository, oversized transfer, missing digest, expired/wrong-scope/
publication-shaped responses, rejected registry auth and worker loss failed
closed, and worker staging was removed. It does not deploy or verify real
provider IAM, Cosign signing, the application owner DB/CAS, or fleet readiness.
