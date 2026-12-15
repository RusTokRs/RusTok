/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_ui_i18n::{
    BundleBuildError, I18nError, MessageKeyError, UiMessages, extract_locale_entry_schemas,
    fluent_args, validate_message_attribute, validate_message_key,
};

fn strip_bidi_isolates(value: &str) -> String {
    value.replace(['\u{2068}', '\u{2069}'], "")
}

const EN: &str = r#"
-brand = RusTok
field = Name
    .placeholder = Enter { $subject } for { -brand }
    .aria-label = Name field
only-default = Default value
"#;

const RU: &str = r#"
-brand = РусТок
field = Имя
    .aria-label = Поле имени
"#;

static MESSAGES: UiMessages = UiMessages::new("en", &[("en", EN), ("ru", RU)]);

#[test]
fn compound_message_attributes_format_and_fall_back_independently() {
    let prepared = MESSAGES
        .prepare()
        .expect("compound catalog should validate");
    let args = fluent_args!(subject = "profile");

    assert_eq!(
        strip_bidi_isolates(&prepared.format_attribute(
            Some("en"),
            "field",
            "placeholder",
            Some(&args),
            "fallback",
        )),
        "Enter profile for RusTok"
    );
    assert_eq!(
        strip_bidi_isolates(&prepared.format_attribute(
            Some("ru-RU"),
            "field",
            "placeholder",
            Some(&args),
            "fallback",
        )),
        "Enter profile for RusTok"
    );
    assert_eq!(
        prepared.format_attribute(Some("ru-RU"), "field", "aria-label", None, "fallback",),
        "Поле имени"
    );
}

#[test]
fn locale_provenance_reports_exact_parent_and_default_sources() {
    let prepared = MESSAGES.prepare().expect("catalog should validate");

    let exact = prepared
        .try_format_with_locale(Some("ru-RU"), "field", None)
        .expect("ru parent should resolve");
    assert_eq!(exact.value(), "Имя");
    assert_eq!(exact.locale(), "ru");

    let default = prepared
        .try_format_with_locale(Some("ru-RU"), "only.default", None)
        .expect("default should resolve");
    assert_eq!(default.value(), "Default value");
    assert_eq!(default.locale(), "en");
    assert_eq!(
        prepared.available_locales().collect::<Vec<_>>(),
        vec!["en", "ru"]
    );
}

#[test]
fn entry_schema_keeps_value_and_attribute_contracts_separate() {
    let schemas = extract_locale_entry_schemas("en", EN).expect("schema should parse");
    let field = schemas.get("field").expect("field schema");

    assert!(
        field
            .value
            .as_ref()
            .expect("field value")
            .variables
            .is_empty()
    );
    assert_eq!(
        field.attributes["placeholder"]
            .variables
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["subject"]
    );
}

#[test]
fn strict_schema_resolves_transitive_message_and_term_variables() {
    const DEFAULT: &str = r#"
-brand = { $brand }
base = Hello, { $name } from { -brand(brand: "RusTok") }
welcome = { base }
"#;
    const INVALID: &str = r#"
-brand = { $brand }
base = Привет, { $user } от { -brand(brand: "RusTok") }
welcome = { base }
"#;

    let messages = UiMessages::new("en", &[("en", DEFAULT), ("ru", INVALID)]);
    let error = messages
        .prepare()
        .expect_err("transitive variable mismatch must fail startup");

    assert!(matches!(
        error,
        BundleBuildError::MessageSchemaMismatch {
            locale,
            message,
            expected,
            actual,
        } if locale == "ru"
            && message == "base"
            && expected == vec!["name".to_string()]
            && actual == vec!["user".to_string()]
    ));
}

#[test]
fn strict_schema_rejects_missing_and_cyclic_references_at_startup() {
    let missing = UiMessages::new("en", &[("en", "welcome = { absent }\n")]);
    assert!(matches!(
        missing.prepare(),
        Err(BundleBuildError::UnresolvedReference { .. })
    ));

    let cyclic = UiMessages::new("en", &[("en", "first = { second }\nsecond = { first }\n")]);
    assert!(matches!(
        cyclic.prepare(),
        Err(BundleBuildError::CyclicReference { .. })
    ));
}

#[test]
fn strict_graph_checks_exact_targets_and_nested_reference_cycles() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};

    for (source, reference) in [
        ("owner =\n    .label = Label\napp = { owner }\n", "owner"),
        ("owner = Value\napp = { owner.label }\n", "owner.label"),
        (
            "-brand = Brand\napp = { -brand.gender ->\n    [short] Short\n   *[other] Other\n}\n",
            "-brand.gender",
        ),
    ] {
        assert!(
            matches!(
                extract_locale_entry_schemas("en", source),
                Err(BundleBuildError::UnresolvedReference { reference: target, .. })
                    if target == reference
            ),
            "{source}"
        );
        assert!(
            matches!(
                build_fluent_bundle("en", source),
                Err(BundleBuildError::UnresolvedReference { reference: target, .. })
                    if target == reference
            ),
            "{source}"
        );
    }

    for source in [
        "app = { NUMBER(shared.label) }\nshared = Value\n    .label = { app }\n",
        "-brand = Brand\n    .gender = { app }\napp = { -brand.gender ->\n    [short] Short\n   *[other] Other\n}\n",
        "app = { $choice ->\n    [safe] Safe\n   *[other] { app }\n}\n",
    ] {
        assert!(
            matches!(
                extract_locale_entry_schemas("en", source),
                Err(BundleBuildError::CyclicReference { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                build_fluent_bundle("en", source),
                Err(BundleBuildError::CyclicReference { .. })
            ),
            "{source}"
        );
    }
}

#[test]
fn message_and_attribute_identifiers_enforce_fluent_grammar() {
    assert!(validate_message_key("account.profile-title").is_ok());
    assert!(validate_message_attribute("aria-label").is_ok());

    for key in [" leading", ".leading", "ключ", "key/value"] {
        assert!(matches!(
            validate_message_key(key),
            Err(I18nError::InvalidMessageKey {
                reason: MessageKeyError::InvalidSyntax,
                ..
            })
        ));
    }

    assert!(matches!(
        validate_message_key("key\u{0085}"),
        Err(I18nError::InvalidMessageKey {
            reason: MessageKeyError::InvalidCharacters,
            ..
        })
    ));
    assert!(matches!(
        validate_message_attribute("aria.label"),
        Err(I18nError::InvalidMessageAttribute {
            reason: MessageKeyError::InvalidSyntax,
            ..
        })
    ));
}

#[test]
fn strict_attribute_errors_are_typed_and_lenient_calls_use_fallback() {
    let prepared = MESSAGES.prepare().expect("catalog should validate");
    let error = prepared
        .try_format_attribute(Some("ru"), "field", "missing", None)
        .expect_err("missing attribute must be typed");

    assert!(matches!(
        error,
        I18nError::AttributeNotFound {
            locale,
            key,
            attribute,
        } if locale == "ru" && key == "field" && attribute == "missing"
    ));
    assert_eq!(
        prepared.format_attribute(Some("ru"), "field", "missing", None, "safe fallback",),
        "safe fallback"
    );
}

#[test]
fn term_argument_binding_does_not_leak_internal_parameter_names() {
    const SOURCE: &str = r#"
-case-brand = { $case } RusTok
literal = { -case-brand(case: "for") }
"#;

    let schemas = extract_locale_entry_schemas("en", SOURCE).expect("schema should parse");
    assert!(
        schemas["literal"]
            .value
            .as_ref()
            .expect("literal value")
            .variables
            .is_empty()
    );

    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    assert_eq!(
        strip_bidi_isolates(&messages.t(Some("en"), "literal", "fallback")),
        "for RusTok"
    );
}

#[test]
fn unbound_term_variables_do_not_become_external_message_arguments() {
    const SOURCE: &str = r#"
-choice = { $kind ->
    [formal] Formal
   *[other] Default
}
bridge = { -choice }
outer = { bridge }
    .label = { -choice(kind: "formal") }
"#;
    let schemas = extract_locale_entry_schemas("en", SOURCE).expect("schema should parse");
    assert!(
        schemas["bridge"]
            .value
            .as_ref()
            .unwrap()
            .variables
            .is_empty()
    );
    assert!(
        schemas["outer"]
            .value
            .as_ref()
            .unwrap()
            .variables
            .is_empty()
    );
    assert!(schemas["outer"].attributes["label"].variables.is_empty());

    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    let args = fluent_args!(kind = "formal");
    assert_eq!(
        strip_bidi_isolates(&messages.format(Some("en"), "outer", Some(&args), "fallback")),
        "Default"
    );
    assert_eq!(
        strip_bidi_isolates(&messages.format_attribute(
            Some("en"),
            "outer",
            "label",
            None,
            "fallback",
        )),
        "Formal"
    );
}

#[test]
fn fluent_number_supports_ordinals_across_catalog_modes() {
    use rustok_ui_i18n::LazyUiMessages;

    const SOURCE: &str = r#"
rank = { NUMBER($count, type: "ordinal") ->
    [one] { $count }st
    [two] { $count }nd
    [few] { $count }rd
   *[other] { $count }th
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("NUMBER is a supported function");
    for (count, expected) in [
        (1, "1st"),
        (2, "2nd"),
        (3, "3rd"),
        (11, "11th"),
        (22, "22nd"),
    ] {
        let args = fluent_args!(count = count);
        for result in [
            eager.try_format(Some("en"), "rank", Some(&args)),
            lazy.try_format(Some("en"), "rank", Some(&args)),
            prepared.try_format(Some("en"), "rank", Some(&args)),
        ] {
            assert_eq!(
                strip_bidi_isolates(&result.expect("ordinal must format")),
                expected,
            );
        }
    }
}

#[test]
fn strict_catalog_rejects_unregistered_functions_even_in_attributes_and_terms() {
    use rustok_ui_i18n::LazyUiMessages;

    const SOURCE: &str = "field = Title\n    .label = { MISSING($date) }\n";
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    for error in [
        eager
            .validate()
            .expect_err("unsupported function must fail validation"),
        lazy.prepare()
            .expect_err("unsupported function must fail preparation"),
    ] {
        assert!(matches!(
            error,
            BundleBuildError::UnsupportedFunction { locale, message, function }
                if locale == "en" && message == "field.label" && function == "MISSING"
        ));
    }
    assert!(matches!(
        extract_locale_entry_schemas("en", "-bad = { UNKNOWN() }\nfield = { -bad }\n"),
        Err(BundleBuildError::UnsupportedFunction { message, function, .. })
            if message == "-bad" && function == "UNKNOWN"
    ));
}

#[test]
fn invalid_function_selectors_and_positional_term_arguments_fail_all_admission_paths() {
    use rustok_ui_i18n::{LazyUiMessages, build_fluent_bundle};

    const UNKNOWN: &str = "value = { MISSING() ->\n    [one] one\n   *[other] hidden failure\n}\n";
    const TERM: &str = "-term = { $kind ->\n    [formal] Formal\n   *[other] Default\n}\nvalue = { -term(\"formal\") }\n";
    for source in [UNKNOWN, TERM] {
        let error = build_fluent_bundle("en", source)
            .err()
            .expect("invalid resource");
        let schema_error = extract_locale_entry_schemas("en", source).unwrap_err();
        for error in [error, schema_error] {
            if source == UNKNOWN {
                assert!(matches!(
                    error,
                    BundleBuildError::UnsupportedFunction { .. }
                ));
            } else {
                assert!(matches!(
                    error,
                    BundleBuildError::InvalidTermArguments { .. }
                ));
            }
        }
    }
    const BUNDLES: &[(&str, &str)] = &[("en", "value = Safe\n"), ("ru", UNKNOWN)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    assert_eq!(eager.t(Some("ru"), "value", "fallback"), "Safe");
    assert_eq!(lazy.t(Some("ru"), "value", "fallback"), "Safe");
    assert!(matches!(
        eager.initialization_diagnostics(),
        [BundleBuildError::UnsupportedFunction { .. }]
    ));
    assert!(matches!(
        lazy.loaded_bundle_diagnostics().next(),
        Some(BundleBuildError::UnsupportedFunction { .. })
    ));
}

#[test]
fn nested_terms_restore_local_scope_across_values_references_and_selects() {
    use rustok_ui_i18n::{LazyUiMessages, build_fluent_bundle, try_build_fluent_catalog};

    const SOURCE: &str = r#"
-inner = { $name }
-outer = { -inner(name: "Inner") } { $name }
bridge = { -inner(name: "Inner") }
-message-outer = { bridge } { $name }
local-bridge = { $name }
-bridge-outer = { -inner(name: "Inner") } { local-bridge }
-local-choice = { $kind ->
    [named] { -inner(name: "Inner") }
   *[other] Other
} { $name }
-middle = { -inner(name: "Inner") } { $name }
-top = { -middle(name: "Middle") } { $name }
-local-optional = { $kind ->
    [named] Wrong
   *[other] Default
}
-local-optional-outer = { -local-optional } { $kind }
value = { -outer(name: "Local") }
message = { -message-outer(name: "Local") }
indirect = { -bridge-outer(name: "Local") }
choice = { -local-choice(kind: "named", name: "Local") }
other = { -local-choice(kind: "other", name: "Local") }
deep = { -top(name: "Outer") }
optional = { -local-optional-outer(kind: "named") }
ordinary = { -outer(name: "Local") } { $name }
field = Label
    .label = { -outer(name: "Local") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let schemas = extract_locale_entry_schemas("en", SOURCE).unwrap();
    for key in [
        "value", "message", "indirect", "choice", "other", "deep", "optional",
    ] {
        assert!(
            schemas[key].value.as_ref().unwrap().variables.is_empty(),
            "{key}"
        );
    }
    assert!(schemas["field"].attributes["label"].variables.is_empty());
    assert_eq!(
        schemas["ordinary"]
            .value
            .as_ref()
            .unwrap()
            .variables
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["name"]
    );
    let raw = build_fluent_bundle("en", SOURCE).unwrap();
    assert!(try_build_fluent_catalog(BUNDLES).is_ok());
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    assert!(lazy.prepare().is_ok());
    let args = fluent_args!(name = "External", kind = "named");
    for (key, expected) in [
        ("value", "Inner Local"),
        ("message", "Inner Local"),
        ("indirect", "Inner Local"),
        ("choice", "Inner Local"),
        ("other", "Other Local"),
        ("deep", "Inner Middle Outer"),
        ("optional", "Default named"),
        ("ordinary", "Inner Local External"),
    ] {
        let message = raw.get_message(key).unwrap();
        let mut errors = Vec::new();
        let output = raw.format_pattern(message.value().unwrap(), Some(&args), &mut errors);
        assert!(errors.is_empty(), "{key}: {errors:?}");
        assert_eq!(strip_bidi_isolates(&output), expected, "{key}");
        for result in [
            eager.try_format(Some("en"), key, Some(&args)),
            lazy.try_format(Some("en"), key, Some(&args)),
            prepared.try_format(Some("en"), key, Some(&args)),
        ] {
            assert_eq!(strip_bidi_isolates(&result.unwrap()), expected, "{key}");
        }
    }
    for result in [
        eager.try_format_attribute(Some("en"), "field", "label", Some(&args)),
        lazy.try_format_attribute(Some("en"), "field", "label", Some(&args)),
        prepared.try_format_attribute(Some("en"), "field", "label", Some(&args)),
    ] {
        assert_eq!(strip_bidi_isolates(&result.unwrap()), "Inner Local");
    }
}

#[test]
fn missing_nested_term_parameter_never_inherits_the_callers_local_or_external_value() {
    use rustok_ui_i18n::{LazyUiMessages, build_fluent_bundle};

    const SOURCE: &str = r#"
-inner = { $name }
-outer = { -inner } { $name }
value = { -outer(name: "Local") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(name = "External");
    let raw = build_fluent_bundle("en", SOURCE).unwrap();
    let message = raw.get_message("value").unwrap();
    let mut errors = Vec::new();
    let output = raw.format_pattern(message.value().unwrap(), Some(&args), &mut errors);
    assert_eq!(errors.len(), 1);
    assert_eq!(strip_bidi_isolates(&output), "{$name} Local");
    for result in [
        eager.try_format(Some("en"), "value", Some(&args)),
        lazy.try_format(Some("en"), "value", Some(&args)),
        prepared.try_format(Some("en"), "value", Some(&args)),
    ] {
        assert!(
            matches!(result, Err(I18nError::FormattingFailed { errors, .. }) if errors.len() == 1)
        );
    }
}

#[test]
fn strict_schema_keeps_safe_nested_terms_and_mutually_exclusive_branches() {
    const SOURCE: &str = r#"
-inner = Inner
-before = { $name } { -inner }
-local-choice = { $kind ->
    [formal] { -inner }
   *[other] { $name }
}
value = { -before(name: "Local") }
choice = { -local-choice(kind: "other", name: "Local") }
ordinary = { -inner } { $name }
"#;
    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    let prepared = messages
        .prepare()
        .expect("safe nesting and disjoint branches");
    assert_eq!(
        strip_bidi_isolates(&prepared.try_format(Some("en"), "value", None).unwrap()),
        "Local Inner"
    );
    assert_eq!(
        strip_bidi_isolates(&prepared.try_format(Some("en"), "choice", None).unwrap()),
        "Local"
    );
    let args = fluent_args!(name = "External");
    assert_eq!(
        strip_bidi_isolates(
            &prepared
                .try_format(Some("en"), "ordinary", Some(&args))
                .unwrap()
        ),
        "Inner External"
    );
}

#[test]
fn every_bundle_admission_path_rejects_invalid_reference_graphs() {
    use rustok_ui_i18n::{
        LazyUiMessages, build_fluent_bundle, build_fluent_catalog_report, try_build_fluent_catalog,
    };

    const MISSING: &str = "value = { absent }\n";
    const CYCLE: &str = "value = { second }\nsecond = { value }\n";
    for (source, expected) in [(MISSING, 1), (CYCLE, 2)] {
        let entries = [("en", source)];
        let error = build_fluent_bundle("en", source).err().unwrap();
        let strict_error = try_build_fluent_catalog(&entries).err().unwrap();
        let report = build_fluent_catalog_report(&entries);
        assert!(report.catalog().is_empty());
        assert_eq!(report.diagnostics().len(), 1);
        for error in [&error, &strict_error, &report.diagnostics()[0]] {
            match expected {
                1 => assert!(matches!(
                    error,
                    BundleBuildError::UnresolvedReference { .. }
                )),
                _ => assert!(matches!(error, BundleBuildError::CyclicReference { .. })),
            }
        }
    }

    const BUNDLES: &[(&str, &str)] = &[("en", "value = Safe\n"), ("ru", MISSING)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    assert_eq!(eager.t(Some("ru"), "value", "fallback"), "Safe");
    assert_eq!(lazy.t(Some("ru"), "value", "fallback"), "Safe");
    assert_eq!(eager.available_locales().collect::<Vec<_>>(), vec!["en"]);
    assert_eq!(lazy.loaded_locales().collect::<Vec<_>>(), vec!["en"]);
    assert!(matches!(
        eager.initialization_diagnostics(),
        [BundleBuildError::UnresolvedReference { .. }]
    ));
    assert!(matches!(
        lazy.loaded_bundle_diagnostics().next(),
        Some(BundleBuildError::UnresolvedReference { .. })
    ));
}

#[test]
fn schema_tooling_and_runtime_reject_shared_identifier_namespace_conflicts() {
    use rustok_ui_i18n::build_fluent_bundle;
    for source in [
        "brand = Brand\n-brand = Term\n",
        "NUMBER = Reserved\n",
        "-DATETIME = Reserved\n",
    ] {
        assert!(matches!(
            extract_locale_entry_schemas("en", source),
            Err(BundleBuildError::DuplicateEntry { .. })
        ));
        assert!(matches!(
            build_fluent_bundle("en", source),
            Err(BundleBuildError::AddResource { .. })
        ));
    }
}

#[test]
fn runtime_admission_retains_full_parser_comment_diagnostics() {
    use rustok_ui_i18n::build_fluent_bundle;
    let bad = "#invalid comment\nvalue = Value\n";
    assert!(matches!(
        extract_locale_entry_schemas("en", bad),
        Err(BundleBuildError::FluentParse { .. })
    ));
    assert!(matches!(
        build_fluent_bundle("en", bad),
        Err(BundleBuildError::FluentParse { .. })
    ));
    const GOOD: &str = "### Resource\n\n## Group\n\n# Message\nvalue = Value\n";
    let messages = UiMessages::new("en", &[("en", GOOD)]);
    assert_eq!(
        messages
            .prepare()
            .unwrap()
            .t(Some("en"), "value", "fallback"),
        "Value"
    );
}

#[test]
fn missing_term_interpolation_is_a_formatting_error_not_successful_placeholder() {
    use rustok_ui_i18n::{LazyUiMessages, build_fluent_bundle};

    const SOURCE: &str = r#"
-name = { $name }
-choice = { $kind ->
    [named] Hello, { $name }
   *[other] Default
}
bridge = { -name }
missing = { bridge }
selected = { -choice(kind: "named") }
optional = { -choice }
provided = { -choice(kind: "named", name: "Ada") }
field = Label
    .label = { -name }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("valid term references");
    // An external argument must not satisfy the missing local parameter.
    let external = fluent_args!(name = "External", kind = "named");
    for key in ["missing", "selected"] {
        for result in [
            eager.try_format(Some("en"), key, Some(&external)),
            lazy.try_format(Some("en"), key, Some(&external)),
            prepared.try_format(Some("en"), key, Some(&external)),
            eager
                .for_locale(Some("en"))
                .try_format(key, Some(&external)),
            lazy.for_locale(Some("en")).try_format(key, Some(&external)),
            prepared
                .for_locale(Some("en"))
                .try_format(key, Some(&external)),
        ] {
            assert!(
                matches!(
                    result,
                    Err(I18nError::FormattingFailed { errors, .. }) if !errors.is_empty()
                ),
                "{key}"
            );
        }
        assert_eq!(
            eager.format(Some("en"), key, Some(&external), "fallback"),
            "fallback"
        );
        assert_eq!(
            lazy.format(Some("en"), key, Some(&external), "fallback"),
            "fallback"
        );
        assert_eq!(
            prepared.format(Some("en"), key, Some(&external), "fallback"),
            "fallback"
        );
    }

    for result in [
        eager.try_format_attribute(Some("en"), "field", "label", None),
        lazy.try_format_attribute(Some("en"), "field", "label", None),
        prepared.try_format_attribute(Some("en"), "field", "label", None),
    ] {
        assert!(matches!(
            result,
            Err(I18nError::FormattingFailed { errors, .. }) if !errors.is_empty()
        ));
    }
    assert_eq!(
        eager.format_attribute(Some("en"), "field", "label", None, "fallback"),
        "fallback"
    );

    for (key, expected) in [("optional", "Default"), ("provided", "Hello, Ada")] {
        for result in [
            eager.try_format(Some("en"), key, Some(&external)),
            lazy.try_format(Some("en"), key, Some(&external)),
            prepared.try_format(Some("en"), key, Some(&external)),
        ] {
            assert_eq!(strip_bidi_isolates(&result.unwrap()), expected);
        }
    }

    // Low-level callers also receive a resolver diagnostic, not just the UI facade.
    let bundle = build_fluent_bundle("en", SOURCE).unwrap();
    let message = bundle.get_message("missing").unwrap();
    let mut errors = Vec::new();
    let _ = bundle.format_pattern(message.value().unwrap(), None, &mut errors);
    assert!(!errors.is_empty());
}

#[test]
fn exhausted_placeable_budget_is_a_typed_error_even_inside_nested_expressions() {
    use fluent_bundle::{FluentError, resolver::ResolverError};
    use rustok_ui_i18n::{LazyUiMessages, build_fluent_bundle};

    // Expanding p6 requires 126 reference placeables, without an excessive
    // authored pattern or a cyclic graph. The nested and literal selectors
    // used to reach an unreachable!() while writing an error placeholder.
    const SOURCE: &str = r#"
seed = x
p1 = { seed }{ seed }
p2 = { p1 }{ p1 }
p3 = { p2 }{ p2 }
p4 = { p3 }{ p3 }
p5 = { p4 }{ p4 }
p6 = { p5 }{ p5 }
nested = { { p6 } }
numeric = { 1 ->
    [1] { p6 }
   *[other] Safe
}
textual = { "yes" ->
    [yes] { p6 }
   *[other] Safe
}
field = Label
    .label = { { p6 } }
safe = { p3 }
"#;
    const EN: &str = r#"
seed = English
p1 = English
p2 = English
p3 = English
p4 = English
p5 = English
p6 = English
nested = English
numeric = English
textual = English
field = English
    .label = English
safe = English
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", EN), ("fr", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("acyclic resource must validate");
    let bundle = build_fluent_bundle("fr", SOURCE).unwrap();
    let expected = FluentError::ResolverError(ResolverError::TooManyPlaceables);
    for key in ["nested", "numeric", "textual"] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        let _ = bundle.format_pattern(message.value().unwrap(), None, &mut errors);
        assert_eq!(errors, vec![expected.clone()], "{key}");
        for result in [
            eager.try_format(Some("fr"), key, None),
            lazy.try_format(Some("fr"), key, None),
            prepared.try_format(Some("fr"), key, None),
        ] {
            assert!(
                matches!(
                    result,
                    Err(I18nError::FormattingFailed { locale, errors, .. })
                        if locale == "fr" && errors == vec![expected.clone()]
                ),
                "{key}"
            );
        }
        assert_eq!(eager.t(Some("fr"), key, "fallback"), "fallback");
        assert_eq!(lazy.t(Some("fr"), key, "fallback"), "fallback");
        assert_eq!(prepared.t(Some("fr"), key, "fallback"), "fallback");
    }
    for result in [
        eager.try_format_attribute(Some("fr"), "field", "label", None),
        lazy.try_format_attribute(Some("fr"), "field", "label", None),
        prepared.try_format_attribute(Some("fr"), "field", "label", None),
    ] {
        assert!(matches!(
            result,
            Err(I18nError::FormattingFailed { errors, .. })
                if errors == vec![expected.clone()]
        ));
    }
    // A previous exhausted resolution does not contaminate later messages.
    assert_eq!(
        strip_bidi_isolates(&eager.t(Some("fr"), "safe", "fallback")),
        "xxxxxxxx"
    );
    assert_eq!(
        strip_bidi_isolates(&lazy.t(Some("fr"), "safe", "fallback")),
        "xxxxxxxx"
    );
}

#[test]
fn inline_placeables_share_the_exact_pattern_placeable_budget() {
    use fluent_bundle::{FluentError, resolver::ResolverError};
    use rustok_ui_i18n::build_fluent_bundle;

    let source = format!(
        "base = {}\nat-limit = {{ base }}\nover-limit = {{ {{ base }} }}\n",
        "{ \"x\" }".repeat(99),
    );
    let bundle = build_fluent_bundle("en", &source).expect("valid nested placeable syntax");
    let mut errors = Vec::new();
    let at = bundle.get_message("at-limit").unwrap();
    let output = bundle.format_pattern(at.value().unwrap(), None, &mut errors);
    assert!(errors.is_empty());
    assert_eq!(strip_bidi_isolates(&output), "x".repeat(99));

    let over = bundle.get_message("over-limit").unwrap();
    let _ = bundle.format_pattern(over.value().unwrap(), None, &mut errors);
    assert_eq!(
        errors,
        vec![FluentError::ResolverError(ResolverError::TooManyPlaceables)]
    );
}

#[test]
fn raw_fluent_cycle_detection_distinguishes_identical_term_patterns() {
    use fluent_bundle::{FluentBundle, FluentError, FluentResource, resolver::ResolverError};

    const SOURCE: &str = r#"
-first = { $kind ->
    [next] { -second(kind: "stop") }
   *[other] Done
}
-second = { $kind ->
    [next] { -second(kind: "stop") }
   *[other] Done
}
value = { -first(kind: "next") }
cycle = { cycle }
safe = Safe
"#;
    // Raw Fluent checks the active runtime path. The UI catalog admission
    // deliberately rejects every reference-graph cycle, even unselected ones.
    let resource = FluentResource::try_new(SOURCE.to_owned()).expect("valid FTL");
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle.add_resource(resource).unwrap();

    let mut errors = Vec::new();
    let message = bundle.get_message("value").unwrap();
    let output = bundle.format_pattern(message.value().unwrap(), None, &mut errors);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(strip_bidi_isolates(&output), "Done");

    let message = bundle.get_message("cycle").unwrap();
    let _ = bundle.format_pattern(message.value().unwrap(), None, &mut errors);
    assert_eq!(
        errors,
        vec![FluentError::ResolverError(ResolverError::Cyclic)]
    );
    errors.clear();

    let message = bundle.get_message("safe").unwrap();
    let output = bundle.format_pattern(message.value().unwrap(), None, &mut errors);
    assert_eq!(output, "Safe");
    assert!(errors.is_empty());

    assert!(matches!(
        extract_locale_entry_schemas("en", SOURCE),
        Err(BundleBuildError::CyclicReference { .. })
    ));
}

#[test]
fn raw_function_failures_are_reported_without_invoking_outer_callbacks() {
    use fluent_bundle::{
        FluentBundle, FluentError, FluentResource, FluentValue, resolver::ResolverError,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const SOURCE: &str = r#"
direct = { FAIL() }
nested = { OUTER(FAIL()) }
wrapped = { OUTER({ FAIL() }) }
bridge = { FAIL() }
reference = { OUTER(bridge) }
unknown = { MISSING() ->
   *[other] Default
}
selector = { FAIL() ->
   *[other] Default
}
missing-arg = { OUTER($missing) }
valid = { OUTER("ok") }
"#;
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle
        .add_function("FAIL", |_, _| FluentValue::Error)
        .unwrap();
    bundle
        .add_function("OUTER", move |_, _| {
            observed.fetch_add(1, Ordering::Relaxed);
            FluentValue::from("Called")
        })
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(SOURCE.to_owned()).unwrap())
        .unwrap();

    for key in ["direct", "nested", "wrapped", "reference", "selector"] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        let _ = bundle.format_pattern(message.value().unwrap(), None, &mut errors);
        assert_eq!(
            errors,
            vec![FluentError::ResolverError(ResolverError::FunctionFailed {
                id: "FAIL".to_string()
            })],
            "{key}"
        );
    }
    for key in ["unknown", "missing-arg"] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        let _ = bundle.format_pattern(message.value().unwrap(), None, &mut errors);
        assert!(
            matches!(
                errors.as_slice(),
                [FluentError::ResolverError(ResolverError::Reference(_))]
            ),
            "{key}"
        );
    }
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    let message = bundle.get_message("valid").unwrap();
    let mut errors = Vec::new();
    assert_eq!(
        bundle.format_pattern(message.value().unwrap(), None, &mut errors),
        "Called"
    );
    assert!(errors.is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn nested_builtin_failures_keep_specific_facade_diagnostics() {
    use fluent_bundle::{FluentError, resolver::ResolverError};
    use rustok_ui_i18n::{LazyUiMessages, build_fluent_bundle};

    const SOURCE: &str = r#"
number = { NUMBER(NUMBER($input)) }
date = { DATETIME($input) }
nested-date = { DATETIME(DATETIME($input)) }
choice = { NUMBER(NUMBER($input)) ->
   *[other] Default
}
valid = { NUMBER(2) }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let bundle = build_fluent_bundle("en", SOURCE).unwrap();
    let args = fluent_args!(input = "invalid");
    assert!(matches!(
        build_fluent_bundle("en", "invalid = { NUMBER(DATETIME($input)) }\\n"),
        Err(BundleBuildError::InvalidNumber { .. })
    ));
    for (key, function) in [
        ("number", "NUMBER"),
        ("choice", "NUMBER"),
        ("date", "DATETIME"),
        ("nested-date", "DATETIME"),
    ] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        let _ = bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors);
        assert_eq!(
            errors,
            vec![FluentError::ResolverError(ResolverError::FunctionFailed {
                id: function.to_string()
            })],
            "{key}"
        );
        for result in [
            eager.try_format(Some("en"), key, Some(&args)),
            lazy.try_format(Some("en"), key, Some(&args)),
            prepared.try_format(Some("en"), key, Some(&args)),
        ] {
            if function == "NUMBER" {
                assert!(
                    matches!(result, Err(I18nError::NumericFormattingFailed { .. })),
                    "{key}"
                );
            } else {
                assert!(
                    matches!(result, Err(I18nError::DateTimeFormattingFailed { .. })),
                    "{key}"
                );
            }
        }
        assert_eq!(
            eager.format(Some("en"), key, Some(&args), "fallback"),
            "fallback"
        );
    }
    assert_eq!(eager.t(Some("en"), "valid", "fallback"), "2");
}

#[test]
fn formatted_output_is_bounded_in_utf8_bytes_across_catalog_facades() {
    use fluent_bundle::{FluentError, resolver::ResolverError};
    use rustok_ui_i18n::{LazyUiMessages, MAX_FORMATTED_BYTES, build_fluent_bundle};

    const SOURCE: &str = "value = { $text }\nrepeat = { $text }{ $text }\nfield = Label\n    .label = { $text }\nsafe = Safe\n";
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let raw = build_fluent_bundle("en", SOURCE).unwrap();
    let limit = MAX_FORMATTED_BYTES;
    let exact = "é".repeat(limit / 2);
    let args = fluent_args!(text = exact.as_str());
    assert_eq!(
        eager.try_format(Some("en"), "value", Some(&args)).unwrap(),
        exact
    );
    let over = format!("{exact}x");
    let args = fluent_args!(text = over.as_str());
    let error = FluentError::ResolverError(ResolverError::OutputLimitExceeded { max_bytes: limit });
    for key in ["value", "repeat"] {
        for result in [
            eager.try_format(Some("en"), key, Some(&args)),
            lazy.try_format(Some("en"), key, Some(&args)),
            prepared.try_format(Some("en"), key, Some(&args)),
        ] {
            assert!(
                matches!(result, Err(I18nError::FormattingFailed { errors, .. }) if errors == vec![error.clone()])
            );
        }
        assert_eq!(
            eager.format(Some("en"), key, Some(&args), "fallback"),
            "fallback"
        );
    }
    assert!(matches!(
        lazy.try_format_attribute(Some("en"), "field", "label", Some(&args)),
        Err(I18nError::FormattingFailed { errors, .. }) if errors == vec![error.clone()]
    ));
    let message = raw.get_message("repeat").unwrap();
    let pattern = message.value().unwrap();
    let half = "a".repeat(limit / 2);
    let args = fluent_args!(text = half.as_str());
    // Each argument fits, but repeated interpolation plus FSI/PDI does not.
    let mut errors = Vec::new();
    assert_eq!(raw.format_pattern(pattern, Some(&args), &mut errors), "");
    assert_eq!(errors, vec![error.clone()]);
    errors.clear();
    let mut streamed = String::new();
    assert!(
        raw.write_pattern(&mut streamed, pattern, Some(&args), &mut errors)
            .is_err()
    );
    assert!(streamed.len() <= limit);
    assert_eq!(errors, vec![error.clone()]);
    assert_eq!(eager.t(Some("en"), "safe", "fallback"), "Safe");

    // The raw single-text fast path is bounded too.
    let source = format!("value = {}\n", "x".repeat(limit + 1));
    let raw = build_fluent_bundle("en", &source).unwrap();
    let message = raw.get_message("value").unwrap();
    let mut errors = Vec::new();
    assert_eq!(
        raw.format_pattern(message.value().unwrap(), None, &mut errors),
        ""
    );
    assert_eq!(errors, vec![error]);
}

#[test]
fn function_arguments_share_a_byte_budget_and_oversized_callbacks_fail() {
    use fluent_bundle::{
        FluentArgs, FluentBundle, FluentError, FluentResource, FluentValue, resolver::ResolverError,
    };
    use rustok_ui_i18n::MAX_FORMATTED_BYTES;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const SOURCE: &str = r#"
multiple = { OUTER($text, $text) }
bridge = { $text }
reference = { OUTER(bridge, bridge) }
oversized = { OUTER(BIG()) }
direct = { BIG() }
valid = { OUTER("ok") }
"#;
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle
        .add_function("OUTER", move |_, _| {
            observed.fetch_add(1, Ordering::Relaxed);
            FluentValue::from("Called")
        })
        .unwrap();
    bundle
        .add_function("BIG", |_, _| {
            FluentValue::from("x".repeat(MAX_FORMATTED_BYTES + 1))
        })
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(SOURCE.to_owned()).unwrap())
        .unwrap();
    let mut args = FluentArgs::new();
    args.set("text", "a".repeat(MAX_FORMATTED_BYTES / 2 + 1));
    let expected = FluentError::ResolverError(ResolverError::OutputLimitExceeded {
        max_bytes: MAX_FORMATTED_BYTES,
    });
    for key in ["multiple", "reference", "oversized", "direct"] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        assert_eq!(
            bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors),
            "",
            "{key}"
        );
        assert_eq!(errors, vec![expected.clone()], "{key}");
    }
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    let message = bundle.get_message("valid").unwrap();
    let mut errors = Vec::new();
    assert_eq!(
        bundle.format_pattern(message.value().unwrap(), None, &mut errors),
        "Called"
    );
    assert!(errors.is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn resolver_work_budget_bounds_numeric_callback_trees_without_placeable_expansion() {
    use fluent_bundle::{
        FluentBundle, FluentError, FluentResource, FluentValue, resolver::ResolverError,
    };
    use rustok_ui_i18n::MAX_RESOLUTION_STEPS;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    // All values are numeric. Each call has at most 64 arguments, and the
    // authored pattern has one placeable. Neither byte nor placeable limits
    // would bound the callback tree.
    let group = format!("SUM({})", vec!["LEAF()"; 64].join(", "));
    let source = format!(
        "large = {{ SUM({}) }}\nsmall = {{ SUM(LEAF(), LEAF()) }}\n",
        vec![group; 64].join(", "),
    );
    let leaves = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&leaves);
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle
        .add_function("LEAF", move |_, _| {
            observed.fetch_add(1, Ordering::Relaxed);
            FluentValue::from(1)
        })
        .unwrap();
    bundle
        .add_function("SUM", |_, _| FluentValue::from(1))
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(source).unwrap())
        .unwrap();
    let message = bundle.get_message("large").unwrap();
    let pattern = message.value().unwrap();
    let expected = FluentError::ResolverError(ResolverError::ResolutionLimitExceeded {
        max_steps: MAX_RESOLUTION_STEPS,
    });
    let mut errors = Vec::new();
    assert_eq!(bundle.format_pattern(pattern, None, &mut errors), "");
    assert_eq!(errors, vec![expected.clone()]);
    let evaluated = leaves.load(Ordering::Relaxed);
    assert!(evaluated > 0 && evaluated < 4096);

    errors.clear();
    let mut streamed = String::new();
    assert!(
        bundle
            .write_pattern(&mut streamed, pattern, None, &mut errors)
            .is_err()
    );
    assert_eq!(errors, vec![expected]);
    assert_eq!(leaves.load(Ordering::Relaxed), evaluated * 2);

    errors.clear();
    let message = bundle.get_message("small").unwrap();
    assert_eq!(
        bundle.format_pattern(message.value().unwrap(), None, &mut errors),
        "1"
    );
    assert!(errors.is_empty());
    assert_eq!(leaves.load(Ordering::Relaxed), evaluated * 2 + 2);
}

#[test]
fn resolver_work_budget_bounds_variant_search_and_attribute_search() {
    use fluent_bundle::{FluentError, resolver::ResolverError};
    use rustok_ui_i18n::{LazyUiMessages, MAX_RESOLUTION_STEPS, build_fluent_bundle};
    use std::fmt::Write as _;

    let mut source = String::from("choice = { $kind ->\n");
    for i in 0..MAX_RESOLUTION_STEPS {
        writeln!(source, "    [key-{i}] Value").unwrap();
    }
    source.push_str("   *[other] Default\n}\nfield = Label\n");
    for i in 0..MAX_RESOLUTION_STEPS {
        writeln!(source, "    .attr-{i} = Value").unwrap();
    }
    source.push_str("    .last = Last\nattribute = { field.last }\nsafe = Safe\n");
    let source: &'static str = Box::leak(source.into_boxed_str());
    let bundles: &'static [(&str, &str)] = Box::leak(Box::new([("en", source)]));
    let eager = UiMessages::new("en", bundles);
    let lazy = LazyUiMessages::new("en", bundles);
    let prepared = eager.prepare().unwrap();
    let raw = build_fluent_bundle("en", source).unwrap();
    let args = fluent_args!(kind = "missing");
    let expected = FluentError::ResolverError(ResolverError::ResolutionLimitExceeded {
        max_steps: MAX_RESOLUTION_STEPS,
    });
    for key in ["choice", "attribute"] {
        let mut errors = Vec::new();
        let message = raw.get_message(key).unwrap();
        assert_eq!(
            raw.format_pattern(message.value().unwrap(), Some(&args), &mut errors),
            ""
        );
        assert_eq!(errors, vec![expected.clone()]);
        for result in [
            eager.try_format(Some("en"), key, Some(&args)),
            lazy.try_format(Some("en"), key, Some(&args)),
            prepared.try_format(Some("en"), key, Some(&args)),
        ] {
            assert!(
                matches!(result,
                    Err(I18nError::FormattingFailed { errors, .. }) if errors == vec![expected.clone()]
                ),
                "{key}"
            );
        }
        assert_eq!(
            eager.format(Some("en"), key, Some(&args), "fallback"),
            "fallback"
        );
    }
    assert_eq!(eager.t(Some("en"), "safe", "fallback"), "Safe");
}

#[test]
fn negative_named_term_parameters_resolve_across_catalog_modes() {
    use rustok_ui_i18n::{LazyUiMessages, UiMessages, extract_locale_entry_schemas};

    const SOURCE: &str = "-amount = { $n }\nvalue = { -amount(n: -2.5) }\n";
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let schema = extract_locale_entry_schemas("en", SOURCE).expect("valid named literal");
    assert!(schema["value"].value.as_ref().unwrap().variables.is_empty());

    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("valid signed term parameter");
    for result in [
        eager.try_format(Some("en"), "value", None),
        lazy.try_format(Some("en"), "value", None),
        prepared.try_format(Some("en"), "value", None),
    ] {
        assert_eq!(strip_bidi_isolates(&result.unwrap()), "-2.5");
    }
}

#[test]
fn malformed_call_arguments_fail_catalog_and_schema_admission() {
    use rustok_ui_i18n::{
        build_fluent_bundle, build_fluent_catalog_report, try_build_fluent_catalog,
    };

    for source in [
        "value = { NUMBER($n minimumFractionDigits: 2) }\n",
        "-term = { $n }\nother = Other\nvalue = { -term(n: other) }\n",
        "-term = { $n }\nother = Other\n    .label = Label\nvalue = { -term(n: other.label) }\n",
        "-term = { $n }\nvalue = { -term(n: NUMBER(2)) }\n",
        "-term = { $a } { $b }\nvalue = { -term(a: 1 b: 2) }\n",
    ] {
        assert!(
            matches!(
                build_fluent_bundle("en", source),
                Err(BundleBuildError::FluentParse { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en", source),
                Err(BundleBuildError::FluentParse { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                try_build_fluent_catalog(&[("en", source)]),
                Err(BundleBuildError::FluentParse { .. })
            ),
            "{source}"
        );
        let report = build_fluent_catalog_report(&[("en", source)]);
        assert!(report.catalog().is_empty());
        assert!(matches!(
            report.diagnostics(),
            [BundleBuildError::FluentParse { .. }]
        ));
    }
}

#[test]
fn correctly_separated_literal_arguments_and_trailing_commas_remain_valid() {
    const SOURCE: &str = r#"
-term = { $a } { $b }
value = { -term(a: "Label", b: -2.5,) }
number = { NUMBER(1,
    minimumFractionDigits: 2,) }
"#;
    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    let prepared = messages
        .prepare()
        .expect("valid comma-delimited literal arguments");
    assert_eq!(
        strip_bidi_isolates(&prepared.try_format(Some("en"), "value", None).unwrap()),
        "Label -2.5"
    );
    assert_eq!(
        prepared.try_format(Some("en"), "number", None).unwrap(),
        "1.00"
    );
}

#[test]
fn resolver_does_not_execute_callbacks_through_failed_selectors_or_arguments() {
    use fluent_bundle::{FluentBundle, FluentResource, FluentValue};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const SOURCE: &str = r#"
selector = { FAIL() ->
    [ok] ok
   *[other] { TOUCH() }
}
missing-selector = { $missing ->
   *[other] { TOUCH() }
}
unknown = { MISSING(TOUCH()) }
arguments = { OUTER(FAIL(), TOUCH()) }
missing-term = { -absent(TOUCH()) }
-term-helper = { TOUCH() }
term = { -term-helper(FAIL()) }
-default-helper = { $optional ->
   *[other] default
}
default = { -default-helper }
good = { TOUCH() }
"#;
    let calls = Arc::new(AtomicUsize::new(0));
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle
        .add_function("TOUCH", {
            let calls = Arc::clone(&calls);
            move |_, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                "called".into()
            }
        })
        .unwrap();
    bundle
        .add_function("FAIL", |_, _| FluentValue::Error)
        .unwrap();
    bundle
        .add_function("OUTER", |_, _| panic!("failed argument reached OUTER"))
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(SOURCE.to_owned()).unwrap())
        .unwrap();

    for key in [
        "selector",
        "missing-selector",
        "unknown",
        "arguments",
        "missing-term",
        "term",
    ] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        let _ = bundle.format_pattern(message.value().unwrap(), None, &mut errors);
        assert!(!errors.is_empty(), "{key}");
        assert_eq!(calls.load(Ordering::Relaxed), 0, "{key}");
    }
    for (key, expected) in [("default", "default"), ("good", "called")] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        assert_eq!(
            bundle.format_pattern(message.value().unwrap(), None, &mut errors),
            expected
        );
        assert!(errors.is_empty(), "{key}");
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn missing_term_attribute_does_not_evaluate_arguments_or_corrupt_parent_frame() {
    use fluent_bundle::{FluentBundle, FluentResource};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const SOURCE: &str = r#"
-inner = Inner
    .kind = named
-outer = { -inner.missing(TOUCH()) ->
    [named] Wrong
   *[other] Wrong
} { $name }
-valid = { -inner.kind ->
    [named] Named
   *[other] Other
} { $name }
bad = { -outer(name: "Local") }
good = { -valid(name: "Local") } { $name }
"#;
    let calls = Arc::new(AtomicUsize::new(0));
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle
        .add_function("TOUCH", {
            let calls = Arc::clone(&calls);
            move |_, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                "called".into()
            }
        })
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(SOURCE.to_owned()).unwrap())
        .unwrap();
    let args = fluent_args!(name = "External");
    let mut errors = Vec::new();
    let message = bundle.get_message("bad").unwrap();
    let output = bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors);
    assert!(!errors.is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    let output = strip_bidi_isolates(&output);
    assert!(output.ends_with("Local"), "{output}");
    assert!(
        !output.contains("External") && !output.contains("Wrong"),
        "{output}"
    );

    errors.clear();
    let message = bundle.get_message("good").unwrap();
    let output = bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(strip_bidi_isolates(&output), "Named Local External");
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}

#[test]
fn placeable_limit_discards_buffered_output_and_fails_streaming() {
    use fluent_bundle::{FluentBundle, FluentError, FluentResource, resolver::ResolverError};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let source = format!(
        "at-limit = {}\nover-limit = {}{{ TOUCH() }}\nsafe = {{ TOUCH() }}\n",
        "{ \"x\" }".repeat(100),
        "{ \"x\" }".repeat(100),
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle.set_use_isolating(false);
    bundle
        .add_function("TOUCH", {
            let calls = Arc::clone(&calls);
            move |_, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                "safe".into()
            }
        })
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(source).unwrap())
        .unwrap();

    let at = bundle.get_message("at-limit").unwrap();
    let over = bundle.get_message("over-limit").unwrap();
    let mut errors = Vec::new();
    assert_eq!(
        bundle.format_pattern(at.value().unwrap(), None, &mut errors),
        "x".repeat(100)
    );
    assert!(errors.is_empty());

    let expected = FluentError::ResolverError(ResolverError::TooManyPlaceables);
    assert_eq!(
        bundle.format_pattern(over.value().unwrap(), None, &mut errors),
        ""
    );
    assert_eq!(errors, vec![expected.clone()]);
    errors.clear();
    let mut streamed = String::new();
    assert!(
        bundle
            .write_pattern(&mut streamed, over.value().unwrap(), None, &mut errors)
            .is_err()
    );
    assert_eq!(errors, vec![expected]);
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    errors.clear();
    let safe = bundle.get_message("safe").unwrap();
    assert_eq!(
        bundle.format_pattern(safe.value().unwrap(), None, &mut errors),
        "safe"
    );
    assert!(errors.is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn raw_runtime_parser_validates_comment_syntax_without_losing_following_entries() {
    use fluent_bundle::FluentResource;
    use fluent_syntax::parser::{ErrorKind, parse, parse_runtime};
    use rustok_ui_i18n::build_fluent_bundle;

    for bad in ["#invalid", "##invalid", "#### invalid", "#\tinvalid"] {
        let source = format!("# valid\r\n{bad}\r\n### valid\r\nvalue = Value\r\n");
        let (_, full_errors) = parse(source.as_str()).expect_err("invalid comment");
        let (_, runtime_errors) = parse_runtime(source.as_str()).expect_err("invalid comment");
        assert_eq!(runtime_errors.len(), 1, "{bad}");
        assert_eq!(
            runtime_errors[0].kind,
            ErrorKind::ExpectedToken(' '),
            "{bad}"
        );
        assert_eq!(runtime_errors[0].kind, full_errors[0].kind, "{bad}");
        let Err((resource, errors)) = FluentResource::try_new(source.clone()) else {
            panic!("raw resource accepted an invalid comment");
        };
        assert_eq!(errors.len(), 1);
        let mut bundle = fluent_bundle::FluentBundle::new(vec!["en".parse().unwrap()]);
        bundle.add_resource(resource).unwrap();
        assert!(bundle.has_message("value"), "{bad}");
        assert!(matches!(
            build_fluent_bundle("en", &source),
            Err(BundleBuildError::FluentParse { .. })
        ));
        assert!(matches!(
            extract_locale_entry_schemas("en", &source),
            Err(BundleBuildError::FluentParse { .. })
        ));
    }

    for source in [
        "#\n##\n###\nvalue = Value\n",
        "value = Value\r\n# valid",
        "value = Value\n###",
    ] {
        assert!(parse(source).is_ok(), "{source}");
        assert!(parse_runtime(source).is_ok(), "{source}");
        assert!(build_fluent_bundle("en", source).is_ok(), "{source}");
    }
}

#[test]
fn explicit_error_arguments_are_not_omitted_optional_selectors() {
    use fluent_bundle::{FluentArgs, FluentBundle, FluentResource, FluentValue};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const SOURCE: &str = r#"
select = { $value ->
    [yes] Yes
   *[other] { TOUCH() }
}
interpolate = { $value }
-optional-helper = { $value ->
    [yes] Yes
   *[other] { TOUCH() }
}
optional = { -optional-helper }
"#;
    let calls = Arc::new(AtomicUsize::new(0));
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle
        .add_function("TOUCH", {
            let calls = Arc::clone(&calls);
            move |_, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                "default".into()
            }
        })
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(SOURCE.to_owned()).unwrap())
        .unwrap();

    let mut invalid = FluentArgs::new();
    invalid.set("value", FluentValue::Error);
    for key in ["select", "interpolate"] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        let _ = bundle.format_pattern(message.value().unwrap(), Some(&invalid), &mut errors);
        assert!(!errors.is_empty(), "{key}");
        assert_eq!(calls.load(Ordering::Relaxed), 0, "{key}");
    }

    let optional = bundle.get_message("optional").unwrap();
    let mut errors = Vec::new();
    assert_eq!(
        bundle.format_pattern(optional.value().unwrap(), Some(&invalid), &mut errors),
        "default"
    );
    assert!(errors.is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn repeated_failed_selectors_bound_retained_diagnostic_payloads() {
    use fluent_bundle::{
        FluentBundle, FluentError, FluentResource,
        resolver::{ResolverError, errors::ReferenceKind},
    };
    use rustok_ui_i18n::MAX_FORMATTED_BYTES;

    // A failed selector reports an owned variable identifier but writes no
    // placeholder. Repeated references can therefore amplify diagnostic
    // storage without crossing the ordinary output or placeable limits.
    let identifier = "x".repeat(MAX_FORMATTED_BYTES / 3 + 1);
    let source = format!(
        "broken = {{ ${identifier} ->\n   *[other] Other\n}}\nvalue = {{ broken }}{{ broken }}{{ broken }}{{ broken }}\nsafe = Safe\n"
    );
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle
        .add_resource(FluentResource::try_new(source).unwrap())
        .unwrap();
    let value = bundle.get_message("value").unwrap();
    let pattern = value.value().unwrap();
    let limit = FluentError::ResolverError(ResolverError::OutputLimitExceeded {
        max_bytes: MAX_FORMATTED_BYTES,
    });
    let mut errors = Vec::new();
    assert_eq!(bundle.format_pattern(pattern, None, &mut errors), "");
    assert_eq!(errors.len(), 3);
    for error in &errors[..2] {
        assert!(matches!(
            error,
            FluentError::ResolverError(ResolverError::Reference(ReferenceKind::Variable { id }))
                if id == &identifier
        ));
    }
    assert_eq!(errors[2], limit);
    errors.clear();
    let mut streamed = String::new();
    assert!(
        bundle
            .write_pattern(&mut streamed, pattern, None, &mut errors)
            .is_err()
    );
    assert_eq!(errors.len(), 3);
    assert_eq!(errors[2], limit);
    errors.clear();
    let safe = bundle.get_message("safe").unwrap();
    assert_eq!(
        bundle.format_pattern(safe.value().unwrap(), None, &mut errors),
        "Safe"
    );
    assert!(errors.is_empty());
}

#[test]
fn argument_budget_counts_numeric_metadata_and_stops_oversized_temporary_writes() {
    use fluent_bundle::{
        FluentArgs, FluentBundle, FluentError, FluentResource, FluentValue,
        resolver::ResolverError,
        types::{FluentNumber, FluentNumberOptions},
    };
    use rustok_ui_i18n::MAX_FORMATTED_BYTES;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const SOURCE: &str = r#"
metadata = { OUTER($n, $n) }
callback = { OUTER(BIG()) }
bridge = { $text }{ TOUCH() }
temporary = { OUTER($text, bridge) }
safe = { OUTER("ok") }
"#;
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle.set_use_isolating(false);
    bundle
        .add_function("OUTER", move |_, _| {
            observed.fetch_add(1, Ordering::Relaxed);
            FluentValue::from(1)
        })
        .unwrap();
    let observed = Arc::clone(&calls);
    bundle
        .add_function("TOUCH", move |_, _| {
            observed.fetch_add(1, Ordering::Relaxed);
            FluentValue::from("Touched")
        })
        .unwrap();
    let number = |bytes| {
        FluentValue::Number(FluentNumber::new(
            1.0,
            FluentNumberOptions {
                currency: Some("x".repeat(bytes)),
                ..Default::default()
            },
        ))
    };
    bundle
        .add_function("BIG", move |_, _| number(MAX_FORMATTED_BYTES + 1))
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(SOURCE.to_owned()).unwrap())
        .unwrap();

    let limit = MAX_FORMATTED_BYTES;
    let mut args = FluentArgs::new();
    args.set("n", number(limit / 2 + 1));
    args.set("text", "x".repeat(limit / 2 + 1));
    let expected =
        FluentError::ResolverError(ResolverError::OutputLimitExceeded { max_bytes: limit });
    for key in ["metadata", "callback", "temporary"] {
        let message = bundle.get_message(key).unwrap();
        let pattern = message.value().unwrap();
        let mut errors = Vec::new();
        assert_eq!(
            bundle.format_pattern(pattern, Some(&args), &mut errors),
            "",
            "{key}"
        );
        assert_eq!(errors, vec![expected.clone()], "{key}");
        let mut streamed = String::new();
        errors.clear();
        assert!(
            bundle
                .write_pattern(&mut streamed, pattern, Some(&args), &mut errors)
                .is_err()
        );
        assert_eq!(errors, vec![expected.clone()], "{key}");
    }
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    args.set("n", number(limit / 2));
    let mut errors = Vec::new();
    let message = bundle.get_message("metadata").unwrap();
    assert_eq!(
        bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors),
        "1"
    );
    assert!(errors.is_empty());
    let safe = bundle.get_message("safe").unwrap();
    assert_eq!(
        bundle.format_pattern(safe.value().unwrap(), None, &mut errors),
        "1"
    );
    assert!(errors.is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[test]
fn dangling_default_markers_fail_catalog_admission_before_resolution() {
    use rustok_ui_i18n::{
        build_fluent_bundle, build_fluent_catalog_report, try_build_fluent_catalog,
    };

    for source in [
        "value = { $n ->\n   *}\n",
        "value = { $n ->\n    [one] One\n   *}\n",
        "value = { $n ->\n    [one] One\n   *\n}\n",
        "field = Field\n    .label = { $n ->\n        [one] One\n       *}\n",
        "-term = { $n ->\n    [one] One\n   *}\nvalue = { -term }\n",
    ] {
        assert!(
            matches!(
                build_fluent_bundle("en", source),
                Err(BundleBuildError::FluentParse { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en", source),
                Err(BundleBuildError::FluentParse { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                try_build_fluent_catalog(&[("en", source)]),
                Err(BundleBuildError::FluentParse { .. })
            ),
            "{source}"
        );
        let report = build_fluent_catalog_report(&[("en", source)]);
        assert!(report.catalog().is_empty());
        assert!(matches!(
            report.diagnostics(),
            [BundleBuildError::FluentParse { .. }]
        ));
    }
}

#[test]
fn raw_none_values_are_not_successful_interpolations_or_callback_results() {
    use fluent_bundle::{FluentArgs, FluentBundle, FluentResource, FluentValue};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const SOURCE: &str = r#"
direct = { $n }
selected = { $n ->
   *[other] { TOUCH() }
}
nested = { TOUCH($n) }
callback = { ABSENT() }
callback-select = { ABSENT() ->
   *[other] { TOUCH() }
}
callback-nested = { TOUCH(ABSENT()) }
-optional-helper = { $n ->
   *[other] Optional
}
optional = { -optional-helper }
safe = Safe
"#;
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle
        .add_function("TOUCH", move |_, _| {
            observed.fetch_add(1, Ordering::Relaxed);
            "Called".into()
        })
        .unwrap();
    bundle
        .add_function("ABSENT", |_, _| FluentValue::None)
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(SOURCE.to_owned()).unwrap())
        .unwrap();
    let mut args = FluentArgs::new();
    args.set("n", FluentValue::None);
    for key in [
        "direct",
        "selected",
        "nested",
        "callback",
        "callback-select",
        "callback-nested",
    ] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        let _ = bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors);
        assert!(!errors.is_empty(), "{key}");
        assert_eq!(calls.load(Ordering::Relaxed), 0, "{key}");
    }
    for (key, expected) in [("optional", "Optional"), ("safe", "Safe")] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        assert_eq!(
            bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors),
            expected
        );
        assert!(errors.is_empty());
    }
}

#[test]
fn public_schema_is_branch_independent_but_runtime_reads_selected_branch_only() {
    use rustok_ui_i18n::{UiMessages, extract_locale_entry_schemas, fluent_args};

    const SOURCE: &str = "branch-label = { $choice ->\n    [named] { $name }\n   *[other] Default\n}\napp-label = { branch-label }\n-brand = { $kind ->\n    [short] Short\n   *[other] Brand\n}\nbrand-label = { -brand }\n";
    let schemas = extract_locale_entry_schemas("en", SOURCE).unwrap();
    assert_eq!(
        schemas["app-label"].value.as_ref().unwrap().variables,
        ["choice".to_string(), "name".to_string()]
            .into_iter()
            .collect()
    );
    assert!(
        schemas["brand-label"]
            .value
            .as_ref()
            .unwrap()
            .variables
            .is_empty()
    );

    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    let prepared = messages.prepare().unwrap();
    let default_args = fluent_args!(choice = "other");
    assert_eq!(
        prepared
            .try_format(Some("en"), "app-label", Some(&default_args))
            .unwrap(),
        "Default"
    );
    let named_args = fluent_args!(choice = "named");
    assert!(
        prepared
            .try_format(Some("en"), "app-label", Some(&named_args))
            .is_err()
    );
    assert!(prepared.try_format(Some("en"), "app-label", None).is_err());
    assert_eq!(
        prepared
            .try_format(Some("en"), "brand-label", None)
            .unwrap(),
        "Brand"
    );
}

#[test]
fn active_call_and_reference_depth_is_bounded_and_next_lookup_recovers() {
    use fluent_bundle::{
        FluentBundle, FluentError, FluentResource, FluentValue, resolver::ResolverError,
    };

    // Each link nests a function argument inside a message reference. This
    // reaches the expression-frame budget before the independent reference
    // depth budget, so assert the first typed limit that is actually reached.
    let mut source = String::new();
    for index in 0..70 {
        source.push_str(&format!(
            "depth-{index} = {{ IDENTITY(depth-{}) }}\n",
            index + 1
        ));
    }
    source.push_str("depth-70 = End\nsafe = { IDENTITY(\"Safe\") }\n");
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle.set_use_isolating(false);
    bundle
        .add_function("IDENTITY", |args, _| match args.first() {
            Some(FluentValue::String(value)) => FluentValue::from(value.to_string()),
            _ => FluentValue::Error,
        })
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(source).unwrap())
        .unwrap();
    let deep = bundle.get_message("depth-0").unwrap();
    let pattern = deep.value().unwrap();
    let expected =
        FluentError::ResolverError(ResolverError::ExpressionDepthLimitExceeded { max_depth: 100 });
    let mut errors = Vec::new();
    assert_eq!(bundle.format_pattern(pattern, None, &mut errors), "");
    assert_eq!(errors, vec![expected.clone()]);

    errors.clear();
    let mut streamed = String::new();
    assert!(
        bundle
            .write_pattern(&mut streamed, pattern, None, &mut errors)
            .is_err()
    );
    assert_eq!(errors, vec![expected]);

    for (key, value) in [("depth-50", "End"), ("safe", "Safe")] {
        errors.clear();
        let message = bundle.get_message(key).unwrap();
        assert_eq!(
            bundle.format_pattern(message.value().unwrap(), None, &mut errors),
            value
        );
        assert!(errors.is_empty());
    }
}

#[test]
fn expression_depth_is_bounded_across_references_and_recovers_after_exhaustion() {
    use fluent_bundle::{
        FluentBundle, FluentError, FluentResource, FluentValue,
        resolver::{MAX_EXPRESSION_DEPTH, ResolverError},
    };
    let nested = |count: usize, leaf: &str| {
        format!("{}{}{}", "PASS(".repeat(count), leaf, ")".repeat(count))
    };
    // Each authored resource expression is below the parser depth limit.
    // Their active runtime call frames accumulate across message references.
    let source = format!(
        "safe = Safe\ninner = {{ {} }}\nat-limit = {{ {} }}\nover-limit = {{ {} }}\n",
        nested(49, "\"x\""),
        nested(49, "inner"),
        nested(50, "inner"),
    );
    let mut bundle: FluentBundle<FluentResource> = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle.set_use_isolating(false);
    bundle
        .add_function("PASS", |positional, _| {
            positional.first().cloned().unwrap_or(FluentValue::Error)
        })
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(source).unwrap())
        .unwrap();

    let at = bundle.get_message("at-limit").unwrap();
    let mut errors = Vec::new();
    assert_eq!(
        bundle.format_pattern(at.value().unwrap(), None, &mut errors),
        "x"
    );
    assert!(errors.is_empty());

    let over = bundle.get_message("over-limit").unwrap();
    let expected = FluentError::ResolverError(ResolverError::ExpressionDepthLimitExceeded {
        max_depth: MAX_EXPRESSION_DEPTH,
    });
    assert_eq!(
        bundle.format_pattern(over.value().unwrap(), None, &mut errors),
        ""
    );
    assert_eq!(errors, vec![expected.clone()]);
    errors.clear();
    let mut streamed = String::new();
    assert!(
        bundle
            .write_pattern(&mut streamed, over.value().unwrap(), None, &mut errors)
            .is_err()
    );
    assert_eq!(errors, vec![expected]);
    errors.clear();
    let safe = bundle.get_message("safe").unwrap();
    assert_eq!(
        bundle.format_pattern(safe.value().unwrap(), None, &mut errors),
        "Safe"
    );
    assert!(errors.is_empty());
}

#[test]
fn nonfinite_callback_results_and_arguments_stop_nested_evaluation() {
    use fluent_bundle::{
        FluentArgs, FluentBundle, FluentError, FluentResource, FluentValue, resolver::ResolverError,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const SOURCE: &str = "direct = { BAD() }\nnested = { TOUCH(BAD(), TOUCH()) }\nargument = { TOUCH($n, TOUCH()) }\nselected = { BAD() ->\n   *[other] { TOUCH() }\n}\nsafe = { TOUCH() }\n";

    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&calls);
        let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
        bundle
            .add_function("BAD", move |_, _| FluentValue::from(invalid))
            .unwrap();
        bundle
            .add_function("TOUCH", move |_, _| {
                observed.fetch_add(1, Ordering::Relaxed);
                FluentValue::from("Safe")
            })
            .unwrap();
        bundle
            .add_resource(FluentResource::try_new(SOURCE.to_owned()).unwrap())
            .unwrap();
        let mut args = FluentArgs::new();
        args.set("n", FluentValue::from(invalid));
        for key in ["direct", "nested", "argument", "selected"] {
            let message = bundle.get_message(key).unwrap();
            let mut errors = Vec::new();
            let _ = bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors);
            assert_eq!(
                errors,
                vec![FluentError::ResolverError(ResolverError::InvalidNumber)],
                "{key}"
            );
            assert_eq!(calls.load(Ordering::Relaxed), 0, "{key}");
        }
        let mut errors = Vec::new();
        let message = bundle.get_message("safe").unwrap();
        assert_eq!(
            bundle.format_pattern(message.value().unwrap(), None, &mut errors),
            "Safe"
        );
        assert!(errors.is_empty());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}
