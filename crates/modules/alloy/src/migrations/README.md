# Alloy schema contribution

The Alloy runtime and global migrator use this same owner-issued migration
source. All eleven numbered migrations retain their identities, relative
order and executable SQL. The two initial schema helpers live here, with
compatibility reexports at the original runtime paths.

This package does not select Alloy's execution engine, scheduler, HTTP or
GraphQL runtime, or module authoring capability. The full historical global
schema inventory still includes Alloy. Omission of the optional runtime
does not remove tables or applied migration history.

Run the owner regressions with:

```shell
cargo test --locked -p alloy-migrations
```
