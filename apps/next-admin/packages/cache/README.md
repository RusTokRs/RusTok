# @rustok/cache-admin

Next.js admin UI for the Cache module.

- Registers the Cache workspace at `/dashboard/cache`.
- Displays the selected backend, deployment source and restart requirement from
  `cacheDeploymentStatus`.
- Displays Redis diagnostics from the separate `cacheHealth` read.
- Uses the host's authenticated GraphQL request context and Fluent catalogs.
