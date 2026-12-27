# Backup ports

The installation-wide operator overview contract contains a bounded archive
catalog page and a schedule observation from one independent PostgreSQL
snapshot. It is not a tenant data port. The embedded provider requires current
trusted host read or manage authority before resolving any database
configuration; neither tenant roles nor request-supplied actor IDs grant
access. Remote transport and credential issuance are not provided by this crate.
DTOs have no database driver, archive bytes, paths, credentials or mutation
capability. See the [owner implementation](../README.md).
