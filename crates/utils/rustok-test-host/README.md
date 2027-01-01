# rustok-test-host

A development dependency for fixtures that need real platform data or
registration. Use `create_project_schema`, `insert_project` and
`insert_language` for language fixtures. AI consumes `language_policy`; Commerce language fixtures select Channel
policy or an independent explicit locale. The `server` feature
provides `bound_table` for service fixtures on an isolated test database.
Bind two handles to distinct projects on the same connection to exercise
data separation. The optional `graphql` feature
provides `graphql_request` for detached schemas with a fresh direct user.
SEO and Forum enable `module-settings` to use the Modules reader through the
application ports. Blog uses the same feature for
`apply_module_access_schema` on migration-backed SQLite and PostgreSQL fixtures.
It installs the module rows, intent generations and grant triggers together.
Other consumers avoid linking the Modules runtime.

On an empty SQLite database, call `setup_module_settings` to create the
schema and a project. Use `create_module_settings_schema` and `insert_project`
instead when a scenario needs a particular domain or identity.
`enable_module` inserts one granted, enabled module. `replace_module_settings`
changes only the settings and modification time of an existing row.
Use `set_module_enabled` to change only the selected project's module state.
Both updates require exactly one matching row. Packages that include a
shared fixture source also declare this dev dependency in their own manifest.

Keep this crate out of production dependency trees and the owner-independent
[`rustok-test-utils`](../rustok-test-utils/README.md).


`setup_project_users` installs a minimal account projection on an isolated
SQLite database for owner fixtures that require user foreign keys.
`active_project` supplies anonymous request state for detached native schemas.
