# Backup Admin API

- `BackupAdmin`: read-only Leptos workspace composed by the manifest registry.
- `translate_ui`: module-owned Fluent lookup for host navigation.
- `transport::fetch_overview`: selects the host transport, consuming the same
  typed Backup overview contract and canonical GraphQL document as the CLI.
- `transport::fetch_restore_review`: exact digest, trusted native registry or
  canonical GraphQL read; no restore authority.
- `model::CatalogPage`: exclusive cursor navigation; no guessed row total.

See the [README](README.md) for supported execution profiles and pending work.
