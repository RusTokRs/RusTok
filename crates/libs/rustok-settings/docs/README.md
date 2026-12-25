# Settings library contract

`ModuleSettingSpec` describes a native module setting and its nested schema.
`validate_module_settings_schema` checks declarations and defaults.
`normalize_module_settings` validates a JSON object and materializes omitted
defaults, returning typed schema and value failures with field paths. A bad
value inside a declared default is a schema failure at its nested path.
Declared options must satisfy the field's bounds. Deserializing schema defaults
or options rejects non-finite numbers, including inside objects and arrays.
The localization helpers check the declaring owner's stable field IDs and
protect sensitivity-fenced paths before projecting localized strings.

Use `parse_settings_json` at the text boundary for a settings document or
field. It checks integer literals at every depth against the inclusive
`i64::MIN..=u64::MAX` domain before JSON decoding. Quoted strings are opaque.
Decimal and exponent forms retain the existing JSON number representation
when it survives serialization and readback. An integral result in the
integer domain must match its decimal digits, with the existing shortest
scientific spelling supported for stored large floats. When the JSON decoder
would round that serialized float to a different integer, the parser emits
the exact integer token. This keeps the value stable across storage and replay.
`setting_value_matches_type` checks the decoded value for both the editor and
the owner. For example, `1.0` is a valid integer field and keeps its float
representation. A decoded value alone cannot reveal the original token.
The schema's `min` and `max` remain finite `f64` bounds, strictly inside
±2^53 for integer fields.

The caller binds the schema to the active package, runs domain validation and
applies authorization. Modules owns the transaction, settings revision,
idempotency receipt and outbox write. Distribution owns the composition digest
and uses the canonical serialization of the admitted schema. The server maps
library errors and settings metadata to its transport contracts.

`cargo test -p rustok-settings --lib` exercises the pure validation contract.
The [implementation plan](implementation-plan.md) records integration evidence
and remaining owner adoption. The [platform Settings contract](../../../../docs/architecture/settings.md)
defines lifecycle behavior and ownership.
