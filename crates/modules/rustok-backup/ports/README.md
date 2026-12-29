# Backup ports

The installation-wide operator overview contract contains a bounded archive
catalog page and a schedule observation from one independent PostgreSQL
snapshot. It is not a tenant data port. The embedded provider requires current
trusted host read or manage authority before resolving any database
configuration; neither tenant roles nor request-supplied actor IDs grant
access. Remote transport and credential issuance are not provided by this crate.
DTOs have no database driver, archive bytes, paths or credentials.
The independent Manage-only `BackupSchedulePort` reads enrolled opaque
vault IDs and schedule configuration, and accepts an exact request UUID,
reviewed expected revision and bounded schedule fields. No caller-supplied
actor, worker, mount or connection. Exact historical receipt is distinct
from the current state; conflicts and uncertain/unavailable results are
typed. Configuration is not capture or restore authority. See the [owner implementation](../README.md).

`BackupManualCapturePort` admits only an exact request UUID and configured
enrolled destination, exposes its exact status with lossless epoch strings,
and permits cancellation of an unclaimed request. All operations require
current host Manage authority. The settings projection is not worker
liveness. A published state carries the archive digest, never execution or
restore authority. Actor, source, worker and physical paths remain private.

`BackupRestoreReviewPort` observes one exact archive SHA-256 against the
trusted native module registry. The sorted union contains source and target
presence/always-on flags, source default and declaration evidence, observed
registry versions, and version relation. Missing optional owners are not
implicitly excluded. Equal versions are not compatibility proof and
additional registered modules do not block membership. The shared strict
decoder rejects missing nullable fields, mismatched digest, contradictory
rows or execution authority. No tenant selection, caller-provided target
inventory, path or credentials are accepted.


`BackupRecoveryStatusPort` resolves one exact recovery operation ID with
current host Read or Manage, exposes its archive digest and contiguous
ordered checkpoints (phase, evidence digest, UTC recorded timestamp), and
refuses missing, inconsistent or unavailable history. The strict decoder
rejects substituted IDs, malformed or incomplete histories, unknown private
fields and authority claims. Verified is a historical checkpoint, not a
live target attestation or permission to restore or serve.
