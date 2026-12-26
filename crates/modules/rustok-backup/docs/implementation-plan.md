# Backup owner implementation plan

## FBA/FFA status

- Canonical target owner: required native Backup (backup, rustok-backup).
- Current scope: independent PostgreSQL recovery operation journal and
  standalone owner initialize/status CLI. No runtime module registration;
  no application migrations, no module-owned UI yet.
- Public operator entry through typed owner ledger and independent recovery
  adapter. The execution adapter must authenticate the signed reviewed
  inputs and operator before calling write methods.
- Storage: separate pinned private PostgreSQL control cluster; immutable
  operation binding and append-only evidence phases, no application table
  dependencies and no event replay.
- Pending: current platform operator/RBAC, authenticated controller
  placement/revocation and rollback evidence, durable request/attempt
  claims, complete recovery/capture/catalog/retention/scheduling operations,
  then Core registration and parity of connected CLI, Leptos and Next Admin.
  Do not declare serving or perform cutover solely from the ledger.

Follow the [Core Backup decision](../../../../DECISIONS/2026-12-26-core-backup-and-offline-restore.md)
and [HARD-304](../../../../docs/verification/PLATFORM_HARDENING_IMPLEMENTATION_PLAN.md).
Targeted independent PostgreSQL operation-journal evidence is pending CI.
