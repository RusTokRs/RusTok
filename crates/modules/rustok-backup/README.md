# rustok-backup

Owner backend slice for the required future Core Backup module. The independent
recovery control ledger is a separate PostgreSQL database outside the
application restore domain. This crate does not yet register a Core module,
schedule backups or expose Admin UI. It cannot authorize serving or cutover.

## Provision and inspect

Provision a new empty, private PostgreSQL database named
`rustok_backup_control_<identity>`, with a non-superuser dedicated owner and
no PUBLIC CONNECT, in a separately administered cluster outside all
application backup/restore domains. Use trusted deployment configuration
(verified TLS and independent backups required for production):

    export RUSTOK_BACKUP_CONTROL_DATABASE_URL=<independent-control-uri>
    export RUSTOK_BACKUP_CONTROL_DATABASE=<pinned-database-name>
    export RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER=<pinned-cluster-system-id>
    export RUSTOK_BACKUP_CONTROL_DATABASE_OID=<pinned-database-oid>
    rustok-backup-control init --confirm
    rustok-backup-control status --operation-id <uuid>

Initialize explicitly once, never during application recovery. The ledger
compares the physical pin on every transaction and refuses the restored
target cluster. A different database in that cluster is not independent.
Production deployment authenticates the endpoint and protects the independent
control store against rollback; a physical identity is not a TLS or rollback
witness. No credentials are taken from archives or stored in ledger events.

## Operation journal

The canonical owner backend exposes the immutable operation binding, exact
reviewed request, archive, actor, target release and physical database
identity. The append-only sequence is:

1. Reviewed: exact request, recorded after the execution adapter verifies
   the signed recovery grant and before any isolated data DDL.
2. Migrated: exact terminal completion receipt digest, after the isolated
   runner commits and publishes the diagnostic receipt.
3. Verified: exact independently attested verification report digest, after
   live journal and schema recheck.

The database enforces operation and phase uniqueness, previous-phase
existence, and refusal of ordinary update/delete/truncate. The owner
locks the immutable operation row before appending. Exact retries return
the same record; conflicting identities or digest changes fail. Renewing an
execution permit for the same reviewed request does not overwrite review
history; a different completed receipt or subsequent verification cannot
replace an earlier checkpoint. Future reapproval needs a separate explicit
record, not a rewrite.
The journal is deliberately not a source of operator/RBAC or serving
authority. Missing/failed independent storage prevents the trusted CLI from
reporting a successful journaled stage. An interrupted data migration can
be reconciled by the exact reviewed request; no automatic cutover is emitted.

## Known limitations / pending implementation

Actual Core composition, connected CLI and both Admin UIs, durable schedules,
archive catalog/retention/operation claims, current operator authorization,
issuer revocation, authenticated endpoint and independent rollback
protection, external effect reconciliation and explicit cutover remain open.
The ledger does not currently journal every capture or ordinary restored
migration phase. See [implementation plan](docs/implementation-plan.md).
