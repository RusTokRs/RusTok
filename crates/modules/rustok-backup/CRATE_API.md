# Backup recovery operation storage

The owner backend provides a separate PostgreSQL append-only recovery
ledger. It is not a registered Core module yet and never opens the restored
application database. Trusted execution adapters verify signatures/current
operator authority before calling it. Records are immutable diagnostic
checkpoints, not cutover or serving permission.

- `ControlDatabaseConfig`: independently configured private control database
  URI and pinned physical identity.
- `RecoveryLedger::initialize`: explicit initialization of a new empty
  control database, never auto-provisioned during a restore.
- `RecoveryLedger::connect`: open the pinned existing control database.
- `RecoveryLedger::begin`, `record_migrated`, `record_verified`: append exact
  evidence digests with immutable operation binding and predecessor checks;
  exact retry returns the earlier record.
- `RecoveryLedger::status`: read the requested operation's ordered history.
