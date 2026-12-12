# CRATE_API: rustok-storage

## 1. Architectural Role & Boundary Enforcement

`rustok-storage` owns runtime storage driver initialization and canonical object-key policies for RusToK:
- **No Domain CRUD Wrapping:** Domain modules consume `Arc<dyn object_store::ObjectStore>` directly. This crate does not wrap `put`/`get`/`delete` or invent proprietary storage facades over `object_store`.
- **Decoupled Physical Placement:** Storage backends (Local filesystem, S3-compatible, or In-Memory) are configured by host composition. Domain modules construct portable logical keys; physical filesystem root directories or cloud bucket names never leak into object identities.
- **Hierarchical & CAS Key Invariants:**
  - *Chronological Keys:* Partitioned by date and terminal byte shard (`namespace/zone/scope/YYYY/MM/DD/shard/id.extension`), preventing filesystem directory node bloat.
  - *Content-Addressed Digest Keys:* Partitioned by SHA-256 two-byte prefixes (`namespace/objects/scope/sha256/aa/bb/full_digest`) for content-addressed CAS artifacts.
  - *Multi-Tenant Isolation:* Scopes enforce tenant boundaries (`tenants/{tenant_id}`, `tenants/{tenant_id}/modules/{module}`, or opaque multi-dimensional namespaces `tenants/{tenant_id}/owners/{owner_id}/instances/{instance_id}`).

---

## 2. Public Surface & Data Structures

### Primary Types & Entrypoints
- `StorageRuntime`: Composite runtime providing storage engine, optional signer, storage kind, and public URL formatting.
  - `from_config(config: &StorageConfig) -> object_store::Result<Self>`
  - `local(config: &LocalStorageConfig) -> object_store::Result<Self>` (synchronous for bootstrap)
  - `local_async(config: &LocalStorageConfig) -> object_store::Result<Self>` (asynchronous for server startup)
  - `in_memory() -> Self` (ephemeral store for tests and fallback contexts)
  - `with_signer(mut self, signer: Arc<dyn Signer>) -> Self`
  - `verify_original_backend()` rejects changes to the original object handle or kind; does not authenticate remote deployment.
  - Unix `local_storage_placement()`: verifies the original native handle and current root device/inode; host-local evidence only.
  - `inspect_local_cleanup_paths(&self, paths: &[Path])` and `sync_local_cleanup_absence(&self, paths: &[Path])`: native Unix maintenance checks and bottom-up directory sync for already-authorized exact ASCII keys; no CRUD or external fence.
  - `public_url(&self, path: &Path) -> Option<String>`
  - `put_options(&self, content_type: impl Into<String>) -> PutOptions`
  - `signed_download_url(&self, path: &Path, expires_in: Duration) -> object_store::Result<Option<String>>`
  - `signed_upload_url(&self, path: &Path, expires_in: Duration) -> object_store::Result<Option<String>>`
- `StorageConfig`: Runtime configuration selecting driver (`Local`, `S3`) and driver-specific parameters.
  - `bind_local_base_dir(&mut self, base_dir: impl AsRef<std::path::Path>)`
- `LocalStorageConfig`: Configuration for local directory storage (`base_dir`, `base_url`, `fsync`).
- `S3StorageConfig`: Configuration for S3-compatible cloud storage (`bucket`, `region`, `endpoint_url`, `access_key_id`, `secret_access_key`, `session_token`, `public_base_url`, `allow_http`, `virtual_hosted_style_request`).
  - Implements custom `Debug` with sensitive access credentials redacted.
- `StorageDriver`: Configuration enum (`Local`, `S3`).
- `StorageKind`: Runtime indicator enum (`Local`, `S3`).
- `ObjectZone`: Storage zone (`Objects`, `Staging`).
- `ObjectScope`: Scoping model (`Tenant(Uuid)`, `TenantModule { tenant_id, module }`, `Namespace { tenant_id, owner_id, instance_id }`, `Platform`).
- `ObjectKey`: Chronological key constructor wrapping `object_store::path::Path`.
- `DigestObjectKey`: SHA-256 content-addressed key constructor wrapping `object_store::path::Path`.

---

The optional [AWS S3 CAS credential fence operator tool](scripts/README.md#aws-s3-cas-credential-fence-maintenance-only)
is a deployment command, not a Rust CRUD abstraction. It adds explicit
prefix denies and bucket configuration guards to a reviewed existing policy;
apply requires an exact plan digest and exclusive policy administration.
Readback is an observation, not an authenticated provider fence certificate.

## 3. Error Contracts & Edge Case Guarantees

- `KeyError`:
  - `InvalidTenantIdentity`: Tenant UUID is nil in tenant or tenant-module scope.
  - `InvalidObjectIdentity`: Chronological object UUID is nil.
  - `InvalidNamespaceIdentity`: Tenant, owner, or instance UUID is nil in namespace scope.
  - `InvalidSegment { name, value }`: Segment exceeds 64 characters, is empty, or contains non-lowercase alphanumeric / non-hyphen characters, uses a Windows device alias, or represents a year outside 0001–9999.
  - `InvalidExtension(String)`: Extension exceeds 16 characters, is empty, or contains non-lowercase alphanumeric characters.
  - `InvalidSha256Digest`: Hex string is not exactly 64 lowercase hexadecimal characters.
- **Path Sanitization & Injection Prevention:** Typed namespace/module/extension segments reject uppercase characters, slashes, backslashes, control characters, and path traversal sequences (`..`). A raw `object_store::Path` is not a typed key and does not establish ownership or authorization.
- **Local trust boundary:** Initialization rejects a symlink/reparse-point root, non-directory, filesystem root, and Unix group/world-writable root. New Unix roots are created with owner-only permissions; with fsync enabled on Unix, the canonical root and every same-device ancestor are synced bottom-up on every initialization, including retries after interrupted provisioning. Mount topology remains host-owned; directory read/sync access is required. Native LocalFileSystem follows descendant symlinks, including out-of-root targets, so the host must exclusively control the tree and its ancestors. This is not a filesystem sandbox. Existing roots are not chmod-ed automatically. Async initialization executes filesystem setup off worker threads.
- **Local Attribute Degradation:** Local filesystem backends reject arbitrary metadata attributes; `put_options()` returns default options for `StorageKind::Local` while preserving `ContentType` on S3.
- **Public delivery:** Local, in-memory and S3 runtimes are private by default (no direct public URL). Blank base disables URL generation. Nonblank bases require HTTP(S) or a single-root relative path without credentials, query, fragment or unsafe path segments. Invalid configuration fails before Local directory creation or S3 construction. Public URL generation requires the canonical `namespace/objects/...` zone and URL-safe segments; staging is never advertised. It does not authorize reads or configure a public origin. The owner must authorize each object and the origin must not expose private keys. Explicit S3 keys must be paired and a configured session token requires that pair.
- **Signing admission:** GET/PUT require a non-empty object key and a lifetime from one second through seven days. The native provider can impose a shorter validity (e.g. temporary credential expiry). Authorization and lifetime selection remain owner responsibilities.
- **Credential Redaction:** `S3StorageConfig` implements custom `Debug` formatting that redacts access keys, secret keys, and session tokens, reporting only whether they are configured.

---

## 4. Concurrency & Concurrency Models

- **Thread-Safe Runtime Sharing:** `StorageRuntime` contains `Arc<dyn ObjectStore>` and optional `Arc<dyn Signer>`, enabling zero-overhead cloning across async tasks and server worker threads.
- **Conditional create & backend-specific CAS:** Owners can use `PutMode::Create` for immutable writes. `PutMode::Update(UpdateVersion)` is not implemented by LocalFileSystem; never assume provider-independent conditional update. Use the owner database for portable lifecycle serialization, and verify any provider-specific CAS contract against the target backend.
- **Multipart Lifecycle Support:** Runtimes support initiated, chunked, and explicitly aborted multipart uploads (`put_multipart`). Controlled abort is not a guarantee against process termination, dropped futures, or ambiguous completion. Owners must track publication, compensate known failures, and use provider lifecycle rules or reviewed offline recovery for abandoned data.

---

## 5. Audit History & Verification Evidence

- **Phase FS-09 Component Audit (2026-10-31):**
  - Standardized `Cargo.toml` (`version.workspace = true`, `edition.workspace = true`, `license.workspace = true`, `rust-version.workspace = true`, `readme = "README.md"`, `repository.workspace = true`, `[package.metadata.docs.rs]`).
  - Recorded review of local, in-memory, and S3 adapter contracts. This historical audit entry is not current-revision execution or live S3 evidence.
  - Authored comprehensive `contract_tests.rs` covering key construction, validation boundaries, custom debug redaction, and runtime options.
  - Verified unit and integration tests:
    - `cargo test -p rustok-storage --lib` (unit & contract tests)
    - `cargo test -p rustok-storage --test object_store_conformance`
  - Clippy verification: 0 warnings with `-D warnings`.


The Linux [offline physical inventory operator tool](scripts/README.md#local-physical-inventory-linux-offline-read-only)
is diagnostic only, not an ObjectStore API, sandbox or cleanup authorization.

The [offline quarantine operator tool](scripts/README.md#local-physical-quarantine-linux-exclusive-offline-maintenance)
is a separate maintenance procedure, not a runtime API or owner lifecycle authority.

The [AWS multipart maintenance operator tool](scripts/README.md#aws-s3-multipart-maintenance-commercial-aws-general-purpose-buckets)
is a scoped deployment procedure, not a serving API or proof of reclamation.

The [AWS exact restore cleanup inspection](scripts/README.md#aws-s3-exact-restore-cleanup-inspection-read-only)
is an offline read-only observation procedure, not an owner authorization
or serving API.

The [AWS exact restore version maintenance](scripts/README.md#aws-s3-exact-restore-version-maintenance-exclusive-offline-maintenance)
procedure is an offline explicit single-version operator mutation, not a
serving API, provider fence or owner lifecycle authority.

## AI capability boundary

No independent Storage agent descriptor, MCP tool, knowledge index or file
catalog is part of this API. AI-generated media uses the existing AI Media
connector and the Media owner. Raw backend operations, signing handles and
operator recovery evidence remain outside agent-facing contracts. Domain
owners enforce access, tenant scope and lifecycle before using this runtime.

### S3 configuration precedence

An explicit endpoint overrides both generic and S3-specific environment
endpoints. The effective endpoint (including inherited endpoints) is
validated before constructing the driver. Explicitly supplied access key,
secret and optional session token form one credential tuple; a token from
the environment is never mixed into it. If no explicit credential tuple
is configured, the native object_store environment and workload credential
chain is preserved. This does not replace host credential or endpoint trust.

### Native Local maintenance preflight

Exact-key cleanup rejects group/world-writable existing descendants as
well as links and other devices. This is consistent with offline inventory
and quarantine checks and applies even when the final object is absent.
The host must provision appropriately protected directories (including the
service umask), and independently exclude writers and mount changes. Native
multipart completion and abort retain the library's semantics; no global
lock, retry wrapper or cancellation guarantee is added here.
