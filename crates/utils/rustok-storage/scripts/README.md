# Scripts

This folder stores scripts that are specific to this crate/module.

Rules:
- Keep module-specific verification, migration, generation, or maintenance scripts here.
- Keep cross-platform orchestration scripts in the repository-level `scripts/` folder.
- When script behavior changes public/runtime contracts, update local docs and central docs accordingly.

## AWS S3 CAS credential fence (maintenance only)

[aws-s3-cas-credential-fence.py](./aws-s3-cas-credential-fence.py) is an
explicit deployment tool for conventional general-purpose buckets in the
commercial AWS partition. It does not administer S3-compatible services or
local filesystems, install a host worker, mutate Modules SQL, or certify
quiescence. It uses AWS CLI v2 with the selected region, fixed AWS HTTPS
endpoint and expected bucket owner on every S3 request.

Run only after the owner has started the irreversible drain and committed
the exact external manifest (drain UUID, manifest SHA-256, full storage target
and principal inventory). Use an isolated trusted deployment-admin session.
Review the manifest's generation-writer IAM roles: all must be dedicated
same-account roles inaccessible to old workers, including via AssumeRole
and credential refresh. This tool does not create, grant, rotate or delete
credentials. Plan v2 reads each exact role with IAM GetRole at the fixed
commercial IAM endpoint (requires iam:GetRole), binds its immutable RoleId
and full trust policy to the reviewed plan, and checks both before and after
policy application or inspection. Review trust policies and the IDs against
the authenticated deployment manifest. A v1 plan is not accepted; create a
new reviewed v2 plan from the actual current policy. An installed v1 policy
can be strengthened by adding the new Deny without replacing its existing
reserved statements. A conflicting installed v2 identity Deny is rejected.

The policy adds four explicit Deny statements, preserving other statements:

- all principals: deny object actions except the enumerated read-only
  actions under `module-artifact/objects/platform/sha256/*`;
- all principals except the exact generation IAM role ARNs: deny object
  actions except reads under `module-artifact/objects/platform/generations/*`;
- independently deny generation mutations unless `aws:userid` matches a
  reviewed immutable IAM RoleId followed by a role session name; recreating
  the same ARN cannot inherit the exception. Both Denies must be passed;
- all principals: deny lifecycle, replication and ownership-control changes
  **at bucket scope**, not just for module artifacts. This intentionally
  affects other workloads sharing the bucket. No new Allow is granted.

The tool refuses buckets with existing lifecycle or replication configuration
(including unrelated or disabled rules) and requires BucketOwnerEnforced.
It never removes rules automatically. Coordinate scheduled lifecycle and
replication work separately, including already accepted actions, inbound
replication, batch jobs and access points. Consider a dedicated artifact
bucket rather than disabling required shared-bucket lifecycle behavior.
AWS documents that existing lifecycle rules are not stopped by bucket
policy; a policy readback alone cannot establish quiescence. See
[AWS bucket policies](https://docs.aws.amazon.com/AmazonS3/latest/userguide/bucket-policies.html)
and [PutBucketPolicy](https://docs.aws.amazon.com/AmazonS3/latest/API/API_PutBucketPolicy.html).

Example (substitute values from the reviewed manifest; use a private
directory outside the checkout for plans and observations):

```sh
umask 077
python3 aws-s3-cas-credential-fence.py --profile deployment-admin plan \
  --bucket "$BUCKET" --owner "$OWNER_ACCOUNT" --region "$REGION" \
  --drain-id "$DRAIN_ID" --manifest-digest "$MANIFEST_DIGEST" \
  --generation-writer-role "$GENERATION_ROLE_ARN" > "$PRIVATE_DIR/plan.json"

# Review exact previous/desired policies, role identities and trust policies,
# and the SHA-256 printed on stderr.
# Obtain exclusive policy administration across all operators/automation;
# PutBucketPolicy does not offer a conditional compare-and-swap.
python3 aws-s3-cas-credential-fence.py --profile deployment-admin apply \
  --plan "$PRIVATE_DIR/plan.json" --confirm-plan-sha256 "$REVIEWED_PLAN_DIGEST" \
  --exclusive-policy-admin > "$PRIVATE_DIR/observation.json"

python3 aws-s3-cas-credential-fence.py --profile deployment-admin inspect \
  --plan "$PRIVATE_DIR/plan.json" --confirm-plan-sha256 "$REVIEWED_PLAN_DIGEST"
```

`plan` and `inspect` are read-only. `apply` refuses drift relative to the
exact reviewed predecessor, conflicting reserved statement IDs and unsafe
preconditions; exact desired-policy replay does not issue another write.
It checks the resulting policy and preconditions again. An error after
policy submission means the outcome is unconfirmed; inspect using the
same plan rather than automatically rolling back or rebuilding it. The policy
mutation explicitly disables AWS CLI automatic retries, regardless of profile
or environment retry settings. Read-only absence responses must match both
the expected AWS error code and the exact operation.
AWS policy administrators (including the bucket owner's root) can still
change the policy. Exclusive administration is an operator requirement,
not a provider-side compare-and-swap or a durable administrator fence.
Role identity/trust readback is a point-in-time observation, not an IAM
issuance lock or an effective permission test; isolate IAM administration
throughout maintenance. The policy does not stop old principals assuming an
already admitted role if trust or other authorization permits it. The
private plan contains IAM trust metadata; retain it outside the checkout.

Successful observations explicitly mark complete credential fencing and
external quiescence as false. Retain the observation with the authenticated
external evidence package. Before Modules' attestation, independently
establish complete target coverage, actual effective denial, generation
role isolation, prevention of old credential reissuance/role assumption,
privileged policy-change controls and all other manifest requirements.
No serving-path activation or FROZEN transition is enabled.

Offline regression source: `python3 -m unittest discover -s . -p 'test_aws_s3_cas_credential_fence.py'`
from this directory. Live AWS verification needs a dedicated non-production
bucket, independent principal/credential matrix and deployment approval.
Regression sources authored; no tests or provider commands were executed.


### Owner-side offline AWS STS issuance

The module owner implements a separate [AWS STS adapter](../../../modules/rustok-modules/src/storage_cutover/aws_sts.rs) through the durable credential broker. This script remains a bucket-policy operator tool, not an issuer. RoleId and trust observations from plan v2 must be independently reviewed for the exact generation target; the adapter accepts a canonical request digest and explicit temporary issuer session. It does not authenticate manifest membership or close other role-assumption paths. No serving composition is wired.

## Local physical inventory (Linux, offline, read-only)

The [local-storage-inventory.py](./local-storage-inventory.py) operator tool
walks the exact configured Local root using descriptor-relative metadata and
no-follow directory opens. It reports staging-shaped sibling files (the
native adapter uses a numeric suffix after a hash sign), hard links, links,
special files, unexpected names, writable subtrees and other-device entries.
It reports logical and allocated bytes per directory entry, not unique disk
blocks or reclaimable bytes; hard links can double-count allocation.

```sh
umask 077
python3 local-storage-inventory.py --root /absolute/instance/storage --offline --limit 100 > /private/location/inventory.json
```

Confirm all writers are stopped, including workers and maintenance jobs;
inspect mounts and prevent concurrent path changes. Use a trusted root and
write the report outside it. The tool does not stop writers, inspect file
contents, follow links, create the root or delete anything. It skips writable
and other-device subtrees (reported explicitly); Linux same-device bind
mounts are not detected, so verify mounts independently. A staging-shaped
name is not evidence of abandonment. Do not delete from this report alone.
Missing/changed entries, permission errors and excessive depth fail the scan.
Samples are bounded, traversal is not; paths and inode evidence are private.
The naming assumption is covered by the native subprocess restart regression
and must be reviewed on adapter upgrades.

Verification (maintainer-run, not executed for this change):

```sh
python3 -m unittest discover -s crates/utils/rustok-storage/scripts -p test_local_storage_inventory.py
cargo test -p rustok-storage --test object_store_conformance local_process_restart_preserves_publication
```

## Local physical quarantine (Linux, exclusive offline maintenance)

After inventory, independently review exact staging siblings against the
installed adapter, owner metadata and a verified backup. Stop every writer,
reader that can mutate, background job and privileged path/mount operator;
verify mount topology including same-device bind mounts. Use an empty,
operator-owned private quarantine directory outside storage, on the same
filesystem. Never use a shared or live tree. Example with reviewed exact paths:

```sh
umask 077
python3 local-storage-quarantine.py plan --root "$STORAGE" --quarantine "$QUARANTINE" \
  --path 'media/objects/example.bin#1' --exclusive-offline > "$PRIVATE_DIR/plan.json"
# Review plan contents and exact digest emitted on stderr before apply.
python3 local-storage-quarantine.py apply --plan "$PRIVATE_DIR/plan.json" \
  --confirm-plan-sha256 "$REVIEWED_PLAN_DIGEST" --exclusive-offline --backup-verified
```

The plan is read-only, limited to 1000 explicitly named single-link regular
files and binds root/parent/file identity. Apply checks the exact plan bytes,
preflights all entries, syncs the quarantine directory and its same-device
ancestor chain, rechecks each file before moving, syncs its contents, creates
a non-overwriting quarantine hard link, syncs quarantine, then removes only
the source name and syncs its parent. It does not permanently delete bytes or
free allocation until a separately reviewed retention/purge step. There is
no automatic rollback: after any failure (including fsync failure), preserve
both trees and the plan, inspect every path and inode, and resolve manually.
A crash between link and unlink may leave both names; nonempty quarantine
rejects replay. No conditional unlink by inode or mount fencing is supplied;
operator flags acknowledge, but do not establish, external exclusivity and
backup verification. Never infer abandonment from age or naming alone.

Verification source (not run): `python3 -m unittest discover -s crates/utils/rustok-storage/scripts -p test_local_storage_quarantine.py`.

## AWS S3 multipart maintenance (commercial AWS general-purpose buckets)

`aws-s3-multipart-maintenance.py` provides read-only inventory and exact
single-upload plan/inspect/apply. It uses AWS CLI v2, fixed AWS HTTPS region
endpoint and expected bucket owner on every request. It is not a generic
S3-compatible tool. Inventory requires an explicit owner-zone-scope prefix;
service markers paginate uploads and parts, verifying echoed bucket/prefix or
bucket/key/upload ID on every page (maximum 10,000 rows / 200 pages;
exceeding either fails rather than silently truncating). Inventory includes
current Lifecycle and versioning configuration for review, not coverage proof.

```sh
umask 077
python3 aws-s3-multipart-maintenance.py --profile maintenance inventory \\
  --bucket "$BUCKET" --owner "$ACCOUNT" --region "$REGION" --prefix "$OWNER_PREFIX" > "$PRIVATE_DIR/inventory.json"
python3 aws-s3-multipart-maintenance.py --profile maintenance plan \\
  --bucket "$BUCKET" --owner "$ACCOUNT" --region "$REGION" --prefix "$OWNER_PREFIX" \\
  --key "$EXACT_KEY" --upload-id "$EXACT_UPLOAD_ID" > "$PRIVATE_DIR/plan.json"
# Review the plan and digest, verify abandonment and external drain first.
python3 aws-s3-multipart-maintenance.py --profile maintenance apply \\
  --plan "$PRIVATE_DIR/plan.json" --confirm-plan-sha256 "$REVIEWED_PLAN_DIGEST" \\
  --exclusive-drain --owner-approved-abandonment
python3 aws-s3-multipart-maintenance.py --profile maintenance inspect \\
  --plan "$PRIVATE_DIR/plan.json" --confirm-plan-sha256 "$REVIEWED_PLAN_DIGEST"
```

Apply rechecks the exact key/upload ID, initiation time, all listed parts,
Lifecycle and versioning before a single abort request. It does not abort
other uploads of the same key, delete completed objects/versions, or change
bucket configuration. No CLI automatic retries. An uncertain or partial
outcome requires inspect before any further action; never recreate a plan to
blindly repeat an abort. Inspect checks both multipart listing and ListParts;
Only an exact ListParts NoSuchUpload together with absence from the upload
listing establishes the tool's absence observation; successful ListParts
with zero parts does not. AWS warns
that concurrent part requests may finish after abort; observation of absence
is not physical reclamation or external quiescence proof. Stop and fence all
writers/credentials and in-flight requests, coordinate scheduled lifecycle
work and privileged administration, and independently confirm that the owner
no longer needs the selected upload before any mutation. Flags acknowledge,
not establish, those requirements. Plans contain private keys and upload IDs.

Review `AbortIncompleteMultipartUpload` rules for explicit prefixes and age
appropriate to the longest supported upload/retry window. Tag-based filters
are unsupported for this action. Do not replace existing Lifecycle rules
or conflict with an active CAS cutover fence. Versioning is a separate review:
noncurrent versions and delete markers are not incomplete multipart parts.
Provider references: [AbortMultipartUpload](https://docs.aws.amazon.com/AmazonS3/latest/API/API_AbortMultipartUpload.html),
[ListMultipartUploads](https://docs.aws.amazon.com/AmazonS3/latest/API/API_ListMultipartUploads.html),
[Lifecycle examples](https://docs.aws.amazon.com/AmazonS3/latest/userguide/lifecycle-configuration-examples.html).

Offline regression source (unrun): `python3 -m unittest discover -s crates/utils/rustok-storage/scripts -p test_aws_s3_multipart_maintenance.py`.

## AWS S3 exact restore cleanup inspection (read-only)

`aws-s3-restore-cleanup-inspect.py` consumes a reviewed owner export of
the immutable restore cleanup authorization. It is a commercial AWS
general-purpose bucket tool; no S3-compatible backend claim. Prepare a
private JSON selection with exactly these fields:

- `schema`: `rustok-aws-s3-restore-cleanup-selection-v1`;
- `target`: bucket, owner (12-digit expected AWS account), region;
- `tenant_id`, `data_owner_id`, `namespace_instance_id`, `snapshot_id`,
  `restore_id`, `cancel_id`, `evidence_id`: canonical non-nil UUIDs;
- `inventory_digest`, `evidence_digest`, `deployment_digest`: canonical
  sha256 commitments from the owner decision and independently reviewed
  deployment record;
- `target_keys`: the exact ordered authorization list (at most 64), not
  keys reconstructed from a bucket listing.

The operator must export the authorization under tenant scope and verify
every field/key against the immutable owner ledger. There is no automatic
export or authenticated host composition. The selection file hash checks
reviewed bytes, not the truth or provenance of those bytes.

```sh
umask 077
python3 aws-s3-restore-cleanup-inspect.py --profile maintenance \
  --selection "$PRIVATE_DIR/selection.json" \
  --confirm-selection-sha256 "$REVIEWED_SELECTION_DIGEST" > "$PRIVATE_DIR/observation.json"
```

Read-only requests use the shared AWS CLI adapter, fixed HTTPS endpoint,
expected bucket owner, service markers and bounded responses. It performs
two complete scans of each exact key: current object listing, all object
versions (including null versions and delete markers), and multipart
upload IDs. Prefix neighbors count against the scan budget but are never
reported as selected objects. Both scans and Lifecycle/versioning
observations must agree. Global limits: 512 pages, 10,000 rows, 4 MiB report.
Any malformed, incomplete, denied or changed observation fails closed.
Exit 0 means empty listings, 2 means complete nonempty listings (report
still emitted), 1 means inspection failure. The report and its SHA-256
digest must be retained privately. No version deletion, marker removal,
multipart abort or policy change is performed.

Two consistent scans are not an atomic provider snapshot. Even empty
listings cannot establish revoked credentials, prevented reissuance,
absence of outstanding provider requests, actual deployment identity,
or physical reclamation. Delete markers and versions are distinct, and
removing a marker can expose historical data. Do not use this report alone
as a finalization digest or hold-release authority. Independently fence
all writers, privileged operators, lifecycle/replication and restoration
paths, verify backend identity and retention requirements, and revalidate
the owner evidence at completion. AWS provider references:
[ListObjectVersions](https://docs.aws.amazon.com/AmazonS3/latest/API/API_ListObjectVersions.html),
[ListMultipartUploads](https://docs.aws.amazon.com/AmazonS3/latest/API/API_ListMultipartUploads.html).
Offline regression source (unrun):
`python3 -m unittest discover -s crates/utils/rustok-storage/scripts -p test_aws_s3_restore_cleanup_inspect.py`.

## AWS S3 exact restore version maintenance (exclusive offline maintenance)

The single-version tool `aws-s3-restore-version-maintenance.py` reuses the
reviewed exact restore selection above and the same two-pass inspector.
It operates only on commercial AWS general-purpose buckets with versioning
enabled, MFA Delete disabled, no Object Lock configuration and no Lifecycle
or replication configuration. Access denial or uncertain configuration
fails closed. This conservative scope intentionally excludes protected
buckets and mutable null versions. Never disable protections to use it.

Only an already hidden exact restore key (one latest delete marker, no
current payload and no listed multipart uploads) is eligible. Remove
noncurrent payload versions individually before any delete marker; a marker
must never expose an older payload. Choose a single non-null Version ID
from the reviewed listing; no wildcard, batch, unversioned delete,
governance bypass, MFA secret, or automatic retry is supported.

```sh
umask 077
python3 aws-s3-restore-version-maintenance.py --profile maintenance plan \
  --selection "$PRIVATE_DIR/selection.json" --confirm-selection-sha256 "$REVIEWED_SELECTION_DIGEST" \
  --key "$EXACT_KEY" --version-id "$EXACT_VERSION_ID" --kind version > "$PRIVATE_DIR/version-plan.json"
# Submit the exact reviewed plan to the Modules owner; no direct apply command.
python3 aws-s3-restore-version-maintenance.py --profile maintenance inspect \
  --plan "$PRIVATE_DIR/version-plan.json" --confirm-plan-sha256 "$REVIEWED_PLAN_DIGEST"
```

For marker removal use a newly reviewed plan with `--kind delete_marker`
only after no payload versions remain for that key. The Modules owner checks
the full reviewed inventory and bucket protections before one exact DELETE,
requires matching acknowledgement, and rechecks the expected inventory
difference. The Python CLI cannot issue deletion. Inspect returns 2 for
unchanged listings, 0 for exact expected absence and 1 for failure or drift.
Neither an observation nor an uncertain response is retry or release authority.

Retain all historical journals and original plans, including empty or partial
intent/receipt files. Seal and export them for the immutable owner import below.
Owner admission is not itself proof of external writer, provider, mount,
credential or policy exclusion. Existing replicas, backups,
in-flight requests, or physical allocation may survive. No finalization
authority or production integration is supplied. Review the AWS
[DeleteObject](https://docs.aws.amazon.com/AmazonS3/latest/API/API_DeleteObject.html),
[Object Lock configuration](https://docs.aws.amazon.com/AmazonS3/latest/API/API_GetObjectLockConfiguration.html)
and [delete marker](https://docs.aws.amazon.com/AmazonS3/latest/userguide/ManagingDelMarkers.html)
contracts. Offline regression source (unrun):
`python3 -m unittest discover -s crates/utils/rustok-storage/scripts -p test_aws_s3_restore_version_maintenance.py`.

## AWS S3 abandoned restore writer fence (exclusive maintenance)

`aws-s3-restore-writer-fence.py` prepares and applies a reviewed, additive
bucket policy for an irrevocably abandoned **whole** namespace instance,
not merely the selected keys. Independently authenticate that abandonment
and the deployment before applying. It denies every object action except
enumerated reads and cleanup actions to all principals on that namespace;
the cleanup exception is separately constrained by both the exact dedicated
same-account IAM role ARN and its immutable RoleId. It grants no rights.
In particular, no principal (including a newly issued cleanup session)
can PUT, copy into, complete multipart uploads, or replicate into that
namespace through the denied S3 actions after effective policy enforcement.
Other namespaces are not included in the object denies. The bucket-wide
configuration deny also prevents versioning, lifecycle, replication, Object
Lock and ownership changes; coordinate with every bucket owner before
applying. Prefer dedicated buckets. The tool has no removal, role rotation
or rollback command. Conflicting reserved statements and the AWS policy
size limit fail closed.

```sh
umask 077
python3 aws-s3-restore-writer-fence.py --profile deployment-admin plan --selection "$PRIVATE_DIR/selection.json" --confirm-selection-sha256 "$REVIEWED_SELECTION_DIGEST" --cleanup-role "$DEDICATED_CLEANUP_ROLE" > "$PRIVATE_DIR/fence-plan.json"
# Review exact namespace, role ID/trust, policy and canonical sha256: digest.
python3 aws-s3-restore-writer-fence.py --profile deployment-admin apply --plan "$PRIVATE_DIR/fence-plan.json" --confirm-plan-sha256 "$REVIEWED_FENCE_DIGEST" --exclusive-policy-admin --owner-approved-namespace-abandonment
python3 aws-s3-restore-writer-fence.py --profile deployment-admin inspect --plan "$PRIVATE_DIR/fence-plan.json" --confirm-plan-sha256 "$REVIEWED_FENCE_DIGEST"
```

The tool reuses CAS policy transport, predecessor/readback and immutable
role identity validation. It requires BucketOwnerEnforced, matching region,
enabled versioning, no MFA Delete, Object Lock, lifecycle or replication.
Existing IAM grants and trust must independently restrict the dedicated
cleanup role to the intended exact operations; do not grant it to serving
workers. Role trust readback is not a credential issuance lock. Policy
propagation, already admitted requests, existing lifecycle/replication
effects, access paths, privileged policy replacement, bucket recreation and
actual deployment identity require separate controls. S3 policy replacement
is not compare-and-swap. No production worker or completion verifier is
wired; the exact-version operator journal remains a separate offline gate.
Do not release holds on policy readback alone. See AWS
[API policy actions](https://docs.aws.amazon.com/AmazonS3/latest/userguide/using-with-s3-policy-actions.html)
and [bucket policy limitations](https://docs.aws.amazon.com/AmazonS3/latest/userguide/bucket-policies.html).
Offline regression source (unrun):
`python3 -m unittest discover -s crates/utils/rustok-storage/scripts -p test_aws_s3_restore_writer_fence.py`.

The Modules owner is the sole repository-owned exact-version dispatch path.
The historical local journal is only retained for sealed export and import.
After revoking and draining all legacy dispatch authority and discovering
every historical journal, seal and export each directory (no AWS calls):

```sh
umask 077
python3 aws-s3-restore-version-maintenance.py seal-journal \
  --journal-dir "$DURABLE_JOURNAL_DIR" > "$PRIVATE_DIR/journal-export.json"
```

The permanent seal records the cutover boundary; current code has no local
apply path. Export is deterministic and repeatable; every intent or receipt
filename contributes its physical identity SHA-256, even if the body is
empty or partial. Exact file digest and byte size retain evidence without
inferring settlement. Unknown files, unsafe file types and export bounds
fail closed; a failed export does not remove the seal. The export is bounded
to 8192 records, 64 KiB per record and the existing report size limit.
Keep original journals, seals, plans and exports; authenticate completeness
independently. Never delete a seal or a record to resume dispatch. An old
binary or privileged operator can ignore this cooperative seal. The
distributed import and global identity deny gate are owned by Modules.
Submit all exact raw exports and authenticated source identities in one
complete inventory to the host-only import contract; production transport
and verifier are not composed. Independent reconciliation remains required.
Do not enable the broker merely because export or database import succeeds.

The Modules owner broker calls the pinned Python inspector using
`--aws-executable /absolute/pinned/aws` and `--plan -` (bounded raw plan bytes).
It alone invokes the pinned AWS CLI for the exact version mutation, after
durable owner admission and host-issued attempt-bound temporary credentials.
The concrete pinned STS issuer checks the exact same-account issuer/cleanup
role ARN and immutable IDs, single-issuer trust readback before/after issuance,
900-second session and exact committed request. Its session policy explicitly
denies other actions, resources, versions and resource accounts; reads are
bucket-wide metadata only. IAM session-policy size is bounded to 2048 bytes;
unrepresentable versions fail closed, not broadened. Host authorization is
default-deny. Actual IAM provisioning, administrator exclusion, deployment-level
process containment and independent verification remain production gates. Old deployed binaries and external AWS
clients must be stripped of cleanup authority; removing a CLI command is not
provider-side isolation. A timeout does not prove descendants or provider
effects stopped.

The owner subprocess transport requires Linux. Each AWS/Python invocation
has an isolated process group, bounded output and group termination on
timeout, cancellation, I/O failure and normal completion. The group leader
is retained until the group is signaled, avoiding a signal to a recycled PID.
Do not infer provider quiescence, session revocation or containment of a
process that escapes the group. Host supervisors/cgroups and independent
provider reconciliation remain necessary before production activation.

The concrete restore STS issuer requires the reviewed S3 writer-fence plan.
It binds the exact restore selection, role ARN/ID/trust, additive Denies and
canonical fence digest before admission, then checks the entire live bucket
policy before and after AssumeRole. Bootstrap requires read-only
GetBucketPolicy on the target bucket. Policy drift consumes admission without
dispatch. Canonical fence JSON is restricted to printable ASCII and integers;
unsupported representations fail closed. Readback is not independent proof
of propagation, administrator exclusion or retirement of old credentials.
The independent authorizer remains mandatory.

Storage IAM identity purposes are now globally permanent in the owner DB.
Migration imports existing legacy/generation identity commitments, including
retired registrations, and mirrors subsequent registrations atomically.
Concrete AWS generation issuance claims a distinct generation issuer;
restore admission binds distinct restore cleanup/issuer roles in its
transaction. All use the same canonical account/immutable-role-ID digest.
The registry is a non-serving classification, not provider authorization,
retirement, or revocation. Pre-migration unrecorded issuer identities and
noncanonical historical commitments require independently authenticated
inventory; older binaries and external STS clients must remain fenced.
A recreated role is a new immutable identity, not authorization to replace
an existing reviewed ARN/RoleId fence or to inherit prior permissions.

Before either concrete AWS credential broker may issue a session, the
owner must import one independently authenticated complete historical IAM
inventory. Entries bind canonical account and immutable RoleId, purpose,
and explicit dispatch eligibility; legacy and retired historical roles
must be ineligible. All pre-existing purpose rows must be covered exactly.
The immutable manifest and eligible role map commit atomically with any
missing historical purpose claims. New roles are not automatically allowed
after import; rotation requires a separately designed authenticated extension
protocol. Existing history cannot be overwritten. The host authorizer must
verify complete historical deployments, prior issuer sessions and canonical
identity commitments, including roles absent from previous journals.
Noncanonical or conflicting historical records fail closed and require
independent remediation. The generic credential provider entry is test-only;
production uses the concrete AWS adapter. This inventory is not evidence of
provider-side revocation or quiescence. No AWS policies are changed by import.

## Independent AWS IAM account observation (offline, read-only)

`aws-iam-principal-inventory.py` collects the unfiltered account IAM
authorization details using an independently provisioned, read-only temporary
reviewer role. It checks the exact account, reviewer RoleId and session
identity before and after two full reads, follows service Marker pagination
with bounded pages/items/bytes, rejects duplicate identities, checks all
referenced managed policy default versions and permission boundaries, and
rejects any observed drift. The result covers current IAM users, groups,
roles, managed and inline policies returned by the API. It is not an atomic
AWS snapshot or an effective authorization decision.

Use a trusted Linux reviewer host, immutable pinned AWS CLI v2 installation
and dependencies, separate credentials supplied as explicit environment
variables, and a private output directory. The reviewer role needs
`iam:GetAccountAuthorizationDetails` and STS caller identity access only for
this collector. The tool does not assume a role or run credential helpers.
Do not use the storage issuer or cleanup role as reviewer.

```sh
umask 077
python3 -I -B aws-iam-principal-inventory.py \
  --aws-executable /trusted/aws-cli/v2/current/bin/aws \
  --aws-sha256 "$PINNED_CLI_SHA256" --deployment-id "$DEPLOYMENT_UUID" \
  --account "$ACCOUNT" --reviewer-role-id "$REVIEWER_ROLE_ID" \
  --reviewer-role-name "$REVIEWER_ROLE_NAME" > "$PRIVATE_DIR/iam-observation.json"
```

Use the actual non-symlink executable path and a deployment-pinned digest,
not a digest obtained from an untrusted installation. The exact stdout
bytes (including the newline) are hashed on stderr. A failed/partial
collection is not evidence; only accept a successful exit and matching hash.
Retain privately; IAM policy metadata can be sensitive. The tool is limited
to one commercial AWS account per invocation and refuses partial or oversized
inventories rather than silently truncating them.

The signed principal decision must still be issued independently, after
reviewing historical inventory, provider-side fencing, all relevant accounts,
organization SCPs/RCPs, resource policies, federation and session policies,
external administration and old session exclusion. CloudTrail Event History
alone is regional and limited to 90 days. This unsigned observation always
sets admission authority, historical completeness, effective permissions,
session revocation and quiescence to false. Do not use it as an automatic
signing input. No live AWS operation or test was run during implementation.

Offline regression source: `python3 -m unittest discover -s . -p 'test_aws_iam_principal_inventory.py'`
from this directory.

## Independent historical CloudTrail STS observation (offline)

`aws-cloudtrail-sts-observation.py` analyzes an explicit byte-committed
selection of original gzip CloudTrail log files on a trusted Linux reviewer
host. It accepts only flat filenames, refuses links and nonregular files,
verifies each exact compressed-byte digest, bounds decompression and total
events, rejects conflicting duplicate event IDs, and correlates observed
STS role issuance and assumed-role API use by canonical immutable RoleId
and a domain-separated access-key ID digest. Session names are not unique.
The report never copies session tokens, raw access key IDs or full events.
It preserves missing issuance, inconsistent identity and unresolved expiration
as gaps. Expiration without explicit timezone is not interpreted.

The private selection JSON has exactly these fields:

```json
{
  "schema": "rustok-aws-cloudtrail-archive-selection-v1",
  "deployment_id": "11111111-1111-4111-8111-111111111111",
  "accounts": ["123456789012"],
  "start": "2026-01-01T00:00:00Z",
  "end": "2026-02-01T00:00:00Z",
  "files": [{"name": "example.json.gz", "sha256": "sha256:<64 lowercase hex>"}]
}
```

The interval is half-open; files may contain events outside it. The reviewer
must separately authenticate original AWS log objects, signatures and digest
chains before export, track every required account, region, trail and time
interval, and retain the original source locations/version IDs and validation
output. See [AWS CLI log validation](https://docs.aws.amazon.com/awscloudtrail/latest/userguide/cloudtrail-log-file-validation-cli.html)
and [IAM/STS logging](https://docs.aws.amazon.com/IAM/latest/UserGuide/cloudtrail-integration.html).
AWS validates only logs referenced by corresponding digests. Matching
local file hashes or an empty set of observed sessions is not archive
authenticity, historical coverage, effective permissions or proof of
revocation. Other STS APIs and service/federated issuance paths require
independent investigation. Do not automatically sign an admission from
this report. Keep raw CloudTrail logs and derived metadata private.

```sh
umask 077
python3 -I -B aws-cloudtrail-sts-observation.py \
  --archive-dir "$PRIVATE_LOG_DIR" --manifest "$PRIVATE_SELECTION" \
  --manifest-sha256 "$REVIEWED_SELECTION_SHA256" > "$PRIVATE_DIR/sts-observation.json"
```

Only a successful exit with the exact output-byte hash printed on stderr
is a valid observation. No network, AWS mutation, signing or credential
issuance occurs. Regression source:
`python3 -m unittest discover -s . -p 'test_aws_cloudtrail_sts_observation.py'`.
Tests and live AWS validation were not run during implementation.

## Offline ordinary CloudTrail digest-chain authentication

`aws-cloudtrail-digest-chain.py` independently checks the RSA SHA-256
signature of each selected digest, the signed S3 location, the previous
digest location and uncompressed hash, and every referenced log's exact
uncompressed hash. It additionally pins local compressed bytes and checks
contiguous delivery intervals. The newest digest signature must come
from original S3 object metadata; previous signatures come from the
authenticated successor. No JSON reserialization is used for AWS hashes.

This is a deliberately narrow offline verifier: one commercial account,
region, trail, home region and bucket, ordinary digests newest to oldest,
with an exact delivery interval. A starting digest (all five predecessor
fields null) is accepted only at the lower boundary, using the AWS CLI
literal `null` signing convention. A restart inside the selected interval,
moved objects, unsupported paths and missing references are rejected.
Optional individually signed supplemental backfills are described below.
Empty signed hourly digests are accepted. A delivery interval is not an
event-time completeness assertion. In particular, the reviewer must
separately establish backfill coverage, original S3 provenance, historical
trail settings and all required accounts and regions.

The reviewed chain manifest has exactly these fields:
```json
{
  "schema": "rustok-aws-cloudtrail-digest-chain-v1",
  "deployment_id": "11111111-1111-4111-8111-111111111111",
  "account": "123456789012",
  "region": "us-east-1",
  "home_region": "us-east-1",
  "trail": "review-trail",
  "bucket": "archive-bucket",
  "prefix": "AWSLogs/123456789012/",
  "delivery_start": "2026-01-01T00:00:00Z",
  "delivery_end": "2026-01-01T02:00:00Z",
  "head_signature": "<hex from x-amz-meta-signature>",
  "digests": [{"name":"local-digest.json.gz","object":"<original S3 key>","sha256":"sha256:<compressed hex>"}],
  "logs": [{"name":"local-log.json.gz","object":"<original S3 key>","sha256":"sha256:<compressed hex>"}]
}
```

The separately trusted key bundle uses schema
`rustok-aws-cloudtrail-public-keys-v1`, `region`, and `keys` (each
with `fingerprint`, `valid_from`, `valid_until` in exact UTC seconds and
`der_base64` from the CloudTrail ListPublicKeys response). Obtain keys
from the authenticated regional AWS API with complete pagination; normalize
only timestamps and field names. Pin the bundle's SHA-256 independently
of the untrusted archive selection. Do not accept a caller-selected trust
root. Preserve source versions and metadata separately. Use a protected
Linux reviewer installation with OpenSSL 3 and pinned actual executable,
libraries and all parent directories.

```sh
umask 077
python3 -I -B aws-cloudtrail-digest-chain.py \
  --archive-dir "$PRIVATE_ARCHIVE" --manifest "$CHAIN_MANIFEST" \
  --manifest-sha256 "$CHAIN_SHA256" --trusted-keys "$PINNED_KEYS" \
  --trusted-keys-sha256 "$KEY_BUNDLE_SHA256" --openssl /usr/bin/openssl \
  --openssl-sha256 "$PINNED_OPENSSL_SHA256" > "$PRIVATE_DIR/chain-report.json"
```

Only successful exit and exact stdout-byte hash are accepted. The
`verified_log_files` array binds the exact compressed names/digests that
can be used in the STS selection. Add both `--sts-selection "$PRIVATE_SELECTION"`
and `--sts-selection-sha256 "$REVIEWED_SELECTION_SHA256"` to the same
verification command to produce a combined chain/STS observation. The
bridge verifies signatures first, rejects a different account, deployment
or any differing file selection, and rechecks the exact compressed hashes
during STS parsing. It never accepts an externally supplied "verified"
report as authority. Its component hashes bind the exact component JSON
bytes including the terminating newline. The report explicitly denies admission authority and
historical completeness. See [AWS custom validation](https://docs.aws.amazon.com/awscloudtrail/latest/userguide/cloudtrail-log-file-custom-validation.html)
and [digest structure](https://docs.aws.amazon.com/awscloudtrail/latest/userguide/cloudtrail-log-file-validation-digest-file-structure.html).
No AWS network calls, mutations, signing or revocation. Regression source:
`python3 -m unittest discover -s . -p 'test_aws_cloudtrail_digest_chain.py'`.
Tests and live provider validation were not run during implementation.

### Explicit multi-stream ordinary coverage

Pass `--ordinary-coverage` with the existing command to verify several
account/region/trail streams. The independently reviewed coverage manifest
has exactly these fields:

- `schema`: `rustok-aws-cloudtrail-ordinary-coverage-v1`.
- `deployment_id`, `delivery_start`, `delivery_end`: same format as above.
- `expected_streams`: independently established list (1–128), each with
  exactly `account`, `region`, `trail`, `home_region`, `bucket`, `prefix`.
- `chains`: inline ordinary v1 chain manifests, exactly one per expected
  stream, spanning the complete declared delivery interval.

The separately pinned trusted-keys file has exactly `schema`
(`rustok-aws-cloudtrail-regional-keys-v1`) and `bundles` (one ordinary key
bundle per required region, no duplicates or extra regions). Optional STS
selection must contain the exact union of authenticated compressed logs and
the exact account set. Identical local names/hashes shared across trails are
deduplicated; conflicting local names or original locations fail closed.
STS analysis runs once over the union, allowing cross-account correlation.
Empty authenticated log unions can be analyzed; standalone unverified STS
selection still requires at least one file.

Aggregate digest count, log reference count and decompressed bytes are
bounded by the single-chain limits. The output commits each component
report, coverage manifest and regional key collection. Missing streams,
shortened intervals and broken predecessors fail closed. This does not
discover actual AWS trails or establish that every historical stream was
declared. Disconnected intervals, discovery of all backfills, historical
changes to the stream set, event-time coverage and comparison with the
current IAM registry remain independent review work. No admission authority or historical
completeness is asserted. Source regressions authored, not executed.

### Selected supplemental backfills

The existing chain manifest may include a `backfills` array. Each entry has
exactly `name`, `object` (original `_backfill.json.gz` S3 key), `sha256`,
`signature` (original S3 signature metadata) and `generated_at` (original
`x-amz-meta-backfill-generation-timestamp`, ISO timestamp with timezone).
Acquire and preserve this metadata independently along with the archives.
Pin regional keys for both the ordinary delivery interval and each backfill
generation time; these may be months apart. The verifier checks each
selected supplemental digest and its logs using the existing RSA and hash
verification path. Add the referenced logs to the same `logs` array and
optional STS selection. Repeated log references in supplemental digests
must have the same signed uncompressed hash. Missing, changed or unreferenced
logs fail closed. The ordinary chain must still cover the entire interval;
a backfill cannot repair an ordinary chain gap. The aggregate digest bound
includes supplemental digests. The report records each verified backfill
separately and never asserts that all backfills were discovered or that
their predecessor chain is complete. For discontinuous history, review
each continuous interval independently and retain the uncovered periods.
See the AWS digest structure and [AWS CLI signing implementation](https://github.com/aws/aws-cli/blob/develop/awscli/customizations/cloudtrail/validation.py).
Source regressions authored, not executed.

### Compare a reviewed owner history request with observed IAM roles

When preparing the existing Modules `AwsStoragePrincipalHistory` import,
add `--principal-history FILE --principal-history-sha256 SHA256` and one
`--iam-observation FILE SHA256` per selected account to the authenticated
STS command. Use the exact existing Rust history request JSON
(`evidence_id`, `evidence_digest`, `attestor_id`, `entries` with
`account`, `role_id`, `purpose`, `dispatch_allowed`) and original
current-account IAM observation outputs. No new registry or database
access is involved. The reviewer independently establishes the provenance
and freshness of those snapshots. Hashes bind bytes, not their provenance.
All accounts must match the authenticated STS selection. The comparison
uses the same immutable account/RoleId commitment as the Rust owner and
retains observed role identities even where access-key identity is missing.
It reports proposed dispatch-enabled roles missing from the IAM snapshots,
observed roles absent from the proposed history and current unclassified
role counts. Unclassified AWS roles are not automatically storage roles.
An old role absent from current IAM may still have outstanding sessions.
This is a diagnostic for preparing or reviewing the historical import,
not a readback of the live owner registry (including later admissions or
retirements), proof of current authorization, or a signed admission.
The Modules owner retains its own independent registry checks.
Source regressions authored, not executed.

The STS report classifies each identified session at its explicit event-time
selection end: `observed_expiration_reached`, `potentially_unexpired`, or
`unresolved` (unknown expiration, conflicting issuance/role or inconsistent
observed use). The history comparison aggregates these observations and
unmatched use for each proposed role, and retains the global archive gaps,
including events with no resolvable role or access key. It does not use the
review host clock, infer provider revocation or assume that zero observed
sessions means none exist. This is a diagnostic, not an admission gate.
Prior issuance exclusion and already accepted provider work must still be
independently established by the operator; no automatic IAM mutation or
waiting service is needed. Source regressions authored, not executed.
