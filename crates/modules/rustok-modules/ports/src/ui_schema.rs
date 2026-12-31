use jsonschema::{Draft, PatternOptions, Validator};
use serde_json::Value;
use std::sync::OnceLock;

const MAX_ARTIFACT_SCHEMA_REGEX_BYTES: usize = 64 * 1024;
const UI_CONTRIBUTION_SCHEMA: &str = include_str!("../contracts/ui-contribution.schema.json");

/// Validates one host-rendered artifact UI contribution against the immutable
/// framework-neutral schema bundled with the modules owner. This schema is
/// intentionally separate from descriptor-bundled schemas: it is a platform
/// protocol, not artifact-controlled executable input.
pub(crate) fn validates_ui_contribution(value: &Value) -> bool {
    static VALIDATOR: OnceLock<Validator> = OnceLock::new();

    VALIDATOR
        .get_or_init(|| {
            // INVARIANT: bundled UI_CONTRIBUTION_SCHEMA is static compile-time JSON
            let schema = serde_json::from_str(UI_CONTRIBUTION_SCHEMA)
                .expect("the bundled UI contribution schema must be valid JSON");
            jsonschema::options()
                .with_draft(Draft::Draft202012)
                .should_validate_formats(true)
                .should_ignore_unknown_formats(false)
                .with_pattern_options(
                    PatternOptions::regex()
                        .size_limit(MAX_ARTIFACT_SCHEMA_REGEX_BYTES)
                        .dfa_size_limit(MAX_ARTIFACT_SCHEMA_REGEX_BYTES),
                )
                .build(&schema)
                // INVARIANT: bundled UI_CONTRIBUTION_SCHEMA is static compile-time valid schema
                .expect("the bundled UI contribution schema must compile")
        })
        .is_valid(value)
}
