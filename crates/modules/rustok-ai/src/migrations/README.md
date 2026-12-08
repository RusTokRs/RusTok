# AI schema contribution

The global migrator and AI runtime use this same owner-issued migration source.
The six existing migration files retain their paths, identities and executable
SQL. This crate depends only on the migration infrastructure and does not
select AI inference, provider adapters, workers, UI or Alloy through the AI
server dependency.

The global migration inventory still includes historical AI schema. Omitting
AI deployment membership does not roll back migrations or erase stored data.
Selected-schema installation is a separate admission and journal contract.

Run the owner schema regressions with:

```shell
cargo test --locked -p rustok-ai-migrations
```
