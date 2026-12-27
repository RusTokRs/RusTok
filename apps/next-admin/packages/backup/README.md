# Backup Admin (Next.js)

Module-owned installation-wide Backup overview at `/dashboard/backup`,
registered by the host's existing module registry. It uses DataTableStatic,
DataTableCursorPagination, the host GraphQL gateway and Fluent catalogs.
The host's authenticated operator ingress must present its separate host
credential; no token is written into the browser or derived from tenant roles.
Read refusal, unavailable control store and empty catalog are distinct states.

No capture, retention deletion, restore or schedule mutation is authorized by
the overview. Real browser parity and production ingress provisioning are
tracked by the [Backup owner plan](../../../../crates/modules/rustok-backup/docs/implementation-plan.md).
