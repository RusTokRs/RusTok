# `rustok-storage` documentation

`ObjectScope::Namespace` includes non-nil tenant, owner, and instance UUIDs in
the physical key. Module data upload, objects, snapshot bytes, and restore bytes
use this scope. Display slugs and contract revisions are not physical selectors.
The owning module still controls metadata, serving references, copy intents,
retention, and deletion authorization; a scoped key alone does not fence writes.

`rustok-storage` constructs RusToK's direct `object_store` runtime and owns the
canonical object-key policy. It is infrastructure support, not a domain service
and not the owner of stored objects.

## Responsibilities

- configure local and optional S3-compatible `object_store` implementations;
- expose the direct object handle and optional native signer;
- construct safe chronological and digest-addressed keys;
- validate delivery bases before runtime construction; default to no direct public URLs and expose only owner-approved URL-safe object-zone keys and backend-kind diagnostics;
- document backend durability, concurrency, and operational requirements.

## Non-responsibilities

- no custom storage trait or CRUD facade;
- no global object ledger;
- no media, module, AI, snapshot, or knowledge-source lifecycle state;
- no user-facing directory browser;
- no persisted driver name or layout version.

Owner modules call `ObjectStore` directly and keep their own metadata. Media
queries its database, not object-store listings. Trusted reconciliation and CAS
jobs may list only their controlled namespace prefix.

## Production operations and recovery

- Readiness performs a bounded write/delete probe under
  `platform-health/staging/platform/...` and exports backend kind plus health;
  it never creates domain rows. All runtime hosts probe shared storage regardless of Media compilation; registry-only hosts skip it. Cleanup verifies absence by HEAD before reporting healthy.
- Alert on a failed storage readiness check, Media reconciliation `retry_later`,
  growing `delete_pending` blobs, or staging sessions that remain uncleaned.
- Treat the database as the authoritative index. Never repair an incident by
  deleting rows or scanning all buckets into a new media catalog.
- Run `rustok-cli media reconcile --limit <count>` repeatedly after transient
  storage recovery. Missing objects become explicit failed evidence; pending
  deletes and expired staging objects are retried safely.
- Restore database and object storage from the same recovery point. If that is
  impossible, restore objects first, then run reconciliation and review failed
  assets before reopening writes.
- For Local storage, coordinate filesystem snapshots with database snapshots and
  choose `fsync=true` when the durability requirement outweighs throughput.
  On Unix, every Local initialization with `fsync=true` syncs the canonical
  root and same-device ancestor chain before runtime admission, including
  retry after an interrupted provisioning sync. Mount placement and durable
  mountpoint provisioning remain host responsibilities.
  The portable installer derives its Local base from
  `<instance-root>/storage`; this path may be anywhere supported by the host
  operating system and never enters an object key. New Unix storage directories are created with owner-only permissions; existing roots must not be group/world-writable and are not silently chmod-ed. A filesystem root, file, symlink or Windows reparse-point root is rejected.
- LocalFileSystem follows descendant symlinks (including out-of-root targets); its prefix is not a sandbox. Use a dedicated service account, a protected root and trusted ancestors, restrictive ACLs/permissions for existing trees, and no untrusted shell or archive extraction access. Before adopting a restored tree, inspect it offline for links, special files and unexpected ownership. Never extract an untrusted archive directly into storage. The startup check is not a recursive scan or a defense against concurrent host-level path replacement.
- LocalFileSystem does not implement `PutMode::Update`; portable owner serialization belongs in the database. `fsync=true` improves successful write durability on supported filesystems, but standalone deletes are not fsynced by the adapter and directory fsync is Unix-only. Preserve deletion evidence and retry after recovery rather than assuming physical deletion is durable.
- For S3-compatible storage, configure provider versioning/retention as required
  and a lifecycle rule that aborts incomplete multipart uploads. RusToK still
  calls multipart abort on controlled failure paths.
- Configure explicit S3 access/secret keys together (and the optional session token with that pair), or use provider/environment credentials. Explicit endpoints must use HTTPS unless HTTP is deliberately enabled, and may not contain credentials, queries or fragments. Local and S3 public delivery bases must be HTTP(S) or root-relative, without credentials, query, fragment or unsafe segments. A blank base (the default for all runtimes) disables direct public URLs; it does not disable storage. Direct URLs never describe staging objects. A configured delivery base is only a formatting capability, not an access grant. Do not mount the whole local storage root or grant public S3 access to all objects. Publish only explicitly authorized objects through an owner-controlled route or a separately restricted origin. An existing deployment that intentionally serves direct URLs must explicitly configure its public base and restrict origin access.
- Rotate S3 credentials through host configuration. Presigned URLs are short
  lived and scoped to one exact object key; they are not credentials to persist. Storage rejects empty keys and validity outside one second through seven days. Actual validity may be shorter due to provider credentials. Use shorter owner-specific lifetimes.

The Local/S3 conformance suite is the pre-deployment backend gate. The common suite exercises simultaneous conditional creates with different payloads, complete overwrite snapshots, component-boundary listing, multipart invisibility/abort/ordered completion, range reads and isolated deletion. The common suite attempts cleanup of every synthetic key on ordinary failure; cleanup may itself fail, and process termination can prevent it. Provider lifecycle rules still cover abandoned uploads after process termination. Local runs the same source with fsync disabled and enabled; this is not a power-loss simulation. A subprocess regression exits without
dropping two in-progress multipart handles, reopens the same Local root,
checks preservation of a committed object, invisibility of incomplete objects
in HEAD/list, and successful retry with both fsync settings. Native temporary
files may remain after termination and may not appear in ObjectStore listings.
Never clean by age alone while writers can operate; offline inspection requires
stopping all writers, protecting a backup, and checking the exact adapter
version's staging naming rules. A missing database reference is not deletion
authority. No automatic physical scavenger is installed. The S3 suite requires an explicit test bucket and credentials when enabled; signed PUT and GET are exercised with actual HTTP requests, byte equality, unique keys and cleanup on failure. These are authored regression sources, not current live-provider evidence. For the
Translation expiry fence, run the explicit live probe against the target
provider and bucket:

```sh
cargo test -p rustok-storage --features s3 --test object_store_conformance \
  s3_translation_expiry_fence_conforms -- --ignored --exact
```

Set `RUSTOK_TEST_S3_ENDPOINT`, `RUSTOK_TEST_S3_BUCKET`,
`RUSTOK_TEST_S3_ACCESS_KEY`, and `RUSTOK_TEST_S3_SECRET_KEY` in the environment.
`RUSTOK_TEST_S3_REGION` defaults to `us-east-1`. The probe fails when required
configuration is missing. It uses two disposable keys under a synthetic
tenant in `translation-exchange/objects/`, so it checks the actual namespace
policy. The credentials need permission to write, read and delete those
probe keys. It tests a marker both after an object was created and before a
late create, and checks that no payload survives. In a versioned bucket,
ordinary probe cleanup does not purge noncurrent versions.

### AWS S3 legacy CAS cutover

The [maintenance policy tool](../scripts/README.md#aws-s3-cas-credential-fence-maintenance-only)
implements read-only preflight, reviewed explicit policy application and
readback for commercial AWS general-purpose buckets. Existing lifecycle or
replication configuration prevents application; the policy also denies
bucket-wide lifecycle, replication and ownership-control changes. Policy
replacement disables automatic AWS CLI retries; an uncertain mutation must
be inspected against the reviewed plan rather than submitted blindly. Do not
apply it to a shared serving bucket without coordinated maintenance.
This is not generic S3-compatible or local filesystem enforcement and does
not establish credential reissuance prevention or external quiescence.

## Related documents

- [Implementation plan](./implementation-plan.md)
- [Direct object-store ADR](../../../../DECISIONS/2026-07-22-direct-object-store-runtime-owner-local-lifecycle.md)
- [`rustok-media` documentation](../../../modules/rustok-media/docs/README.md)

### Local physical files

Use the [offline physical inventory](../scripts/README.md#local-physical-inventory-linux-offline-read-only)
to observe native staging siblings and filesystem anomalies omitted by logical
ObjectStore listings. It is Linux-only, reports per-entry logical/allocated
bytes, and never mutates files. It is not a sandbox, writer fence or deletion
plan. Inspect mount topology separately, stop every writer, and review the
adapter naming assumption before any manual recovery.

### Local root durability on retry

With Unix fsync enabled, each startup syncs the canonical root and every
same-device ancestor bottom-up, even if the root already exists. A failed
provisioning sync therefore cannot be bypassed merely by retrying after mkdir.
The configured host must permit directory open/sync on this chain; startup
fails on an error rather than silently admitting weaker durability. Mount
placement and durable mountpoint provisioning remain host responsibilities.
This is not an object-tree sync, filesystem sandbox, or power-loss proof.

The [offline quarantine tool](../scripts/README.md#local-physical-quarantine-linux-exclusive-offline-maintenance)
adds explicitly reviewed, digest-bound plans and a durable link-before-unlink
move into private same-filesystem quarantine. It does not permanently delete
bytes or establish exclusive access; partial outcomes require manual inspection.

### AWS multipart recovery

The [AWS multipart maintenance tool](../scripts/README.md#aws-s3-multipart-maintenance-commercial-aws-general-purpose-buckets)
provides scoped read-only upload inventory, Lifecycle/versioning readback,
and digest-reviewed single-upload abort with ListParts/list verification.
No automatic bucket policy/Lifecycle change or completed-object deletion.
Provider quiescence, actual freed allocation and S3-compatible equivalents
remain separate operational gates. See the operator procedure for required
external fencing and handling uncertain outcomes.

### Native Local cleanup durability

Unix runtime cleanup checks bind the original native object handle to the
canonical root device/inode, reject replaced handles or backend kind, descendant symlinks,
cross-device traversal, group/world-writable descendants and hard-linked present objects, and inspect only
exact canonical ASCII keys already authorized by the owner. After an unlink,
`sync_local_cleanup_absence` checks absence and syncs the surviving containing
directory chain bottom-up to the root, including when automatic cleanup has
removed the immediate parent. It rechecks the chain and root identity; errors
block the owner's terminal decision. These checks run off async worker threads.
In-memory and non-Unix runtimes do not supply native Local durability evidence.

This is not a sandbox or exclusive writer/mount fence; device/inode is not a
globally unique deployment ID. The host must protect the entire tree and
ancestors, establish actual deployment identity and prevent concurrent path
or mount replacement. No physical-sector erasure or power-loss certification
is claimed. The S3 path still requires independent provider-specific evidence.
Regression sources are unrun.

The [exact AWS restore cleanup inspection](../scripts/README.md#aws-s3-exact-restore-cleanup-inspection-read-only)
provides read-only, digest-reviewed selection of abandoned restore keys and
two bounded scans of current objects, historical versions, delete markers
and multipart uploads. It is observation only, not an atomic snapshot,
authenticated deployment identity, writer fence or terminal release authority.
Multipart maintenance now requires ListParts NoSuchUpload rather than an
empty successful part listing for absence. Regression sources are unrun.

The [exact AWS restore version maintenance](../scripts/README.md#aws-s3-exact-restore-version-maintenance-exclusive-offline-maintenance)
procedure prepares evidence for a single reviewed non-null version-specific
deletion for an already hidden abandoned restore key in an unprotected
version-enabled bucket. Payload versions precede all marker removal; live
current objects, multipart uploads, Object Lock, MFA Delete, Lifecycle and
replication prevent this path. The read-only Python tool prepares/inspects
evidence; only the Modules owner admits and dispatches the exact mutation.
No automatic retries, retention bypass or standalone release authority.
Source regressions are unrun.

The Modules owner commits durable exact-version admission before issuing
temporary credentials or provider deletion. The read-only Python inspector
cannot dispatch a mutation. Historical local intents and receipts remain
permanent evidence, including partial records. A cooperative permanent local seal exports
all consumed filename identities, including partial records, without AWS
calls or settlement authority. Modules imports all filename hashes into a
permanent global cutover receipt and denies new dispatch before cutover or
for any consumed identity. Production completeness attestation, external
writer/credential fencing and verification remain open.

The [abandoned restore writer fence](../scripts/README.md#aws-s3-abandoned-restore-writer-fence-exclusive-maintenance)
adds a reviewed AWS bucket-policy deny for all writers in an irrevocably
abandoned namespace. Cleanup is independently constrained by role ARN and
immutable role ID; the policy grants nothing. Bucket configuration is
frozen at bucket scope. Admin exclusion, policy propagation and already
accepted work, authenticated deployment and role issuance, distributed
execution and production completion verification remain separate gates.
