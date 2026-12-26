# Tenant Admin

The Tenant package mounts Root administration at `/dashboard/tenant`. It
uses the [Root Tenant API](../../../../docs/operations/tenant-runtime-profiles.md#root-tenant-administration)
through the authenticated Next Admin gateway. The package displays the
active routing profile, tenant lifecycle and optional native assignments.
An unconfirmed grant command can be retried with exactly the same tenant,
module, expected revision and operation UUID.
