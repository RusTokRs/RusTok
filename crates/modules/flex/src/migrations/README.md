# Flex schema contribution

The Flex runtime and platform migrator share the nine historical numbered
migrations, their dependency declarations and safety metadata through this
package. The cache-generation DDL helpers are shared by all field-definition
owners; existing `flex::cache_generation` imports remain compatible.
Their existing transactional SQLite tests move with the implementation.

This package does not select Flex's GraphQL, REST, translation runtime or
field-definition services. It does not remove any historical migration from
the global schema inventory. In particular Auth's user-field trigger still
requires the shared generation table even when the optional Flex capability
is not installed. Auth and the Forum schema package import this package directly
rather than linking the Flex runtime for their historical triggers. Forum's
runtime retains its attached-field integration. Runtime dependencies of other
owners and exact selected-schema installation are separate concerns.

```shell
cargo test --locked -p flex-migrations
```
