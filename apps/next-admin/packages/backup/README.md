# Backup Admin (Next.js)

Module-owned installation-wide Backup overview at `/dashboard/backup`,
registered by the host's existing module registry. It uses DataTableStatic,
DataTableCursorPagination, the host GraphQL gateway and Fluent catalogs.
The host's authenticated operator ingress must present its separate host
credential; no token is written into the browser or derived from tenant roles.
Read refusal, unavailable control store and empty catalog are distinct states.

The overview itself remains read-only. The separate operator schedule form
loads the Manage-only settings explicitly through the shared GraphQL gateway.
It uses the host's existing shadcn Button, Card, Label, Checkbox, Input and
Select controls, not bespoke controls. The form uses UTC date/time, enrolled
vault IDs and bounded hour interval. A single synchronous mounted-scope lease
keeps the exact request ID/payload through uncertain responses; it validates
the receipt and re-observes current settings before editing again. Discarding
a retry after review does not undo a possible earlier change. No capture,
retention deletion or restoration is authorized. Schedule client and actual
browser mutation evidence remain pending. The real catalog browser gate passed both clients and unchanged catalog in [Admin 52115344557](https://github.com/RusTokRs/RusTok/actions/runs/52115344557). The new schedule gate tests tenant/Read refusal, actual Manage change, lost response followed by exact retry and readback; evidence is pending. Production ingress provisioning is tracked by the [Backup owner plan](../../../../crates/modules/rustok-backup/docs/implementation-plan.md).
