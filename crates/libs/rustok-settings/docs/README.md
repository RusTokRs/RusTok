# Settings library contract

`ModuleSettingSpec` describes a native module setting and its nested schema.
`validate_module_settings_schema` checks declarations and defaults.
`normalize_module_settings` validates a JSON object and materializes omitted
defaults, returning typed schema and value failures with field paths. The
localization helpers check the declaring owner's stable field IDs and protect
sensitivity-fenced paths before projecting localized strings.

The caller binds the schema to the active package, runs domain validation and
applies authorization. Modules owns the transaction, settings revision,
idempotency receipt and outbox write. Distribution owns the composition digest
and uses the canonical serialization of the admitted schema. The server maps
library errors and settings metadata to its transport contracts.

`cargo test -p rustok-settings --lib` exercises the pure validation contract.
The [implementation plan](implementation-plan.md) records integration evidence
and remaining owner adoption. The [platform Settings contract](../../../../docs/architecture/settings.md)
defines lifecycle behavior and ownership.
