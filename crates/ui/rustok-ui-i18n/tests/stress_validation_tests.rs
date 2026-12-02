/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_ui_i18n::bundle::build_fluent_catalog_report;
use rustok_ui_i18n::{BundleBuildError, UiTranslator, try_build_fluent_catalog};

#[test]
fn thousand_message_resource_resolves_across_the_catalog() {
    const MESSAGE_COUNT: usize = 1_000;

    let mut source = String::new();
    for index in 0..MESSAGE_COUNT {
        source.push_str(&format!("item-{index} = Value {index}\n"));
    }

    let entries = [("en", source.as_str())];
    let catalog = try_build_fluent_catalog(&entries).expect("large valid resource should build");
    let translator = UiTranslator::new(&catalog, "en");

    for index in [0, MESSAGE_COUNT / 2, MESSAGE_COUNT - 1] {
        let key = format!("item-{index}");
        let expected = format!("Value {index}");
        assert_eq!(translator.t(Some("en"), &key, "fallback"), expected);
    }
}

#[test]
fn strict_catalog_handles_many_locale_bundles_without_collision() {
    const LOCALE_COUNT: usize = 64;

    let owned: Vec<(String, String)> = (1..=LOCALE_COUNT)
        .map(|index| {
            (
                format!("en-1{index:03}"),
                format!("title = Variant 1{index:03}\n"),
            )
        })
        .collect();
    let entries: Vec<(&str, &str)> = owned
        .iter()
        .map(|(locale, source)| (locale.as_str(), source.as_str()))
        .collect();

    let catalog = try_build_fluent_catalog(&entries).expect("large valid catalog should build");
    assert_eq!(catalog.len(), LOCALE_COUNT);

    let translator = UiTranslator::new(&catalog, "en-1001");
    assert_eq!(
        translator.t(Some("en-1001"), "title", "fallback"),
        "Variant 1001"
    );
    assert_eq!(
        translator.t(Some("en-1064"), "title", "fallback"),
        "Variant 1064"
    );
}

#[test]
fn mixed_malformed_batch_retains_bounded_diagnostics_in_input_order() {
    const VALID_COUNT: usize = 32;
    const INVALID_LOCALE_COUNT: usize = 32;
    const OVERSIZED_LOCALE_COUNT: usize = 32;
    const MALFORMED_RESOURCE_COUNT: usize = 32;

    let mut owned = Vec::<(String, String)>::new();

    for index in 1..=VALID_COUNT {
        owned.push((
            format!("en-1{index:03}"),
            format!("title = Valid 1{index:03}\n"),
        ));
    }

    for index in 0..INVALID_LOCALE_COUNT {
        owned.push((
            format!("invalid!{index}"),
            "title = Invalid locale should be skipped\n".to_string(),
        ));
    }

    for index in 0..OVERSIZED_LOCALE_COUNT {
        owned.push((
            format!("{}-{index}", "x".repeat(96)),
            "title = Oversized locale should be skipped\n".to_string(),
        ));
    }

    for region in 101..(101 + MALFORMED_RESOURCE_COUNT) {
        owned.push((
            format!("fr-{region:03}"),
            "this is not valid fluent".to_string(),
        ));
    }

    let entries: Vec<(&str, &str)> = owned
        .iter()
        .map(|(locale, source)| (locale.as_str(), source.as_str()))
        .collect();
    let report = build_fluent_catalog_report(&entries);

    assert_eq!(report.catalog().len(), VALID_COUNT);
    assert_eq!(
        report.diagnostics().len(),
        INVALID_LOCALE_COUNT + OVERSIZED_LOCALE_COUNT + MALFORMED_RESOURCE_COUNT
    );

    let invalid_end = INVALID_LOCALE_COUNT;
    let oversized_end = invalid_end + OVERSIZED_LOCALE_COUNT;

    for error in &report.diagnostics()[..invalid_end] {
        assert!(matches!(error, BundleBuildError::InvalidLocale { .. }));
    }

    for error in &report.diagnostics()[invalid_end..oversized_end] {
        match error {
            BundleBuildError::LocaleTooLong { length, max_len } => {
                assert!(*length > *max_len);
                assert_eq!(*max_len, 64);
            }
            _ => panic!("expected bounded LocaleTooLong diagnostic, got {error:?}"),
        }
    }

    for error in &report.diagnostics()[oversized_end..] {
        assert!(matches!(error, BundleBuildError::FluentParse { .. }));
    }
}

#[test]
fn deep_reference_graph_validation_uses_an_explicit_worklist() {
    use std::fmt::Write as _;

    const DEPTH: usize = 10_000;
    let mut source = String::new();
    for index in 0..DEPTH {
        writeln!(source, "node-{index:05} = {{ node-{:05} }}", index + 1)
            .expect("writing to a String cannot fail");
    }
    writeln!(source, "node-{DEPTH:05} = {{ $name }}")
        .expect("writing to a String cannot fail");

    let schemas = rustok_ui_i18n::extract_locale_entry_schemas("en", &source)
        .expect("deep acyclic graph must validate");
    assert!(schemas["node-00000"].value.as_ref().unwrap().variables.contains("name"));
    assert_eq!(schemas.len(), DEPTH + 1);

    let cycle = source.replace(
        &format!("node-{DEPTH:05} = {{ $name }}"),
        &format!("node-{DEPTH:05} = {{ node-00000 }}"),
    );
    assert!(matches!(
        rustok_ui_i18n::extract_locale_entry_schemas("en", &cycle),
        Err(BundleBuildError::CyclicReference { .. })
    ));
}

#[test]
fn schema_export_preserves_shared_dependencies_and_term_parameter_isolation() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};

    const SOURCE: &str = r#"
shared = { $name }
    .label = { $label }
left = { shared } { $left }
right = { shared } { $right }
-local = { shared } { $internal }
root = { left } { right } { shared } { -local(name: "Local", internal: "Inner") }
    .label = { shared.label } { $suffix }
after = { root } { root.label }
"#;
    let schemas = extract_locale_entry_schemas("en", SOURCE).unwrap();
    let names = |key: &str| schemas[key].value.as_ref().unwrap().variables.clone();
    assert_eq!(names("shared"), ["name".to_string()].into_iter().collect());
    assert_eq!(names("root"), ["left", "name", "right"].map(str::to_string).into_iter().collect());
    assert_eq!(schemas["root"].attributes["label"].variables,
        ["label", "suffix"].map(str::to_string).into_iter().collect());
    assert_eq!(names("after"),
        ["label", "left", "name", "right", "suffix"].map(str::to_string).into_iter().collect());

    let bundle = build_fluent_bundle("en", SOURCE).expect("shared acyclic dependencies are valid");
    let args = rustok_ui_i18n::fluent_args!(name = "External", left = "L", right = "R", label = "Label", suffix = "S");
    let message = bundle.get_message("root").unwrap();
    let mut errors = Vec::new();
    let output = bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(output.replace(['\u{2068}', '\u{2069}'], ""), "External L External R External Local Inner");
}

#[test]
fn parser_nesting_limit_applies_before_ast_construction_and_recovers() {
    use fluent_syntax::parser::{self, ErrorKind};
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};

    fn nested(depth: usize) -> String {
        format!("{}\"x\"{}", "{ ".repeat(depth), " }".repeat(depth))
    }

    let at_limit = format!("value = {}\n", nested(64));
    assert!(parser::parse(at_limit.as_str()).is_ok());
    assert!(parser::parse_runtime(at_limit.as_str()).is_ok());
    assert!(build_fluent_bundle("en", &at_limit).is_ok());
    assert!(extract_locale_entry_schemas("en", &at_limit).is_ok());

    for depth in [65, 10_000] {
        let source = format!("value = {}\nsafe = Safe\n", nested(depth));
        for (resource, errors) in [
            parser::parse(source.as_str()).unwrap_err(),
            parser::parse_runtime(source.as_str()).unwrap_err(),
        ] {
            assert!(errors.iter().any(|error| matches!(
                &error.kind,
                ErrorKind::NestingLimitExceeded { max_depth: 64 }
            )));
            assert!(resource.body.iter().any(|entry| matches!(
                entry,
                fluent_syntax::ast::Entry::Message(message) if message.id.name == "safe"
            )));
        }
        assert!(matches!(
            build_fluent_bundle("en", &source),
            Err(BundleBuildError::FluentParse { errors, .. })
                if errors.iter().any(|error| error.contains("NestingLimitExceeded"))
        ));
        assert!(matches!(
            extract_locale_entry_schemas("en", &source),
            Err(BundleBuildError::FluentParse { errors, .. })
                if errors.iter().any(|error| error.contains("NestingLimitExceeded"))
        ));
        let report = build_fluent_catalog_report(&[("fr", &source), ("en", "value = Safe\n")]);
        assert!(report.catalog().contains_key("en"));
        assert!(!report.catalog().contains_key("fr"));
    }
}

#[test]
fn parser_bounds_function_calls_and_attributes_without_counting_flat_siblings() {
    use fluent_syntax::parser::{self, ErrorKind};

    let nested_calls = |count: usize| {
        format!("{{ {}1{} }}", "NUMBER(".repeat(count), ")".repeat(count))
    };
    let at_limit = format!("value = {}\n", nested_calls(63));
    assert!(parser::parse(at_limit.as_str()).is_ok());
    assert!(parser::parse_runtime(at_limit.as_str()).is_ok());

    let over = format!(
        "value = Label\n    .detail = {}\nsafe = Safe\n",
        nested_calls(64)
    );
    for (_, errors) in [
        parser::parse(over.as_str()).unwrap_err(),
        parser::parse_runtime(over.as_str()).unwrap_err(),
    ] {
        assert!(errors.iter().any(|error| matches!(
            &error.kind,
            ErrorKind::NestingLimitExceeded { max_depth: 64 }
        )));
    }

    let flat = format!(
        "# {}\nvalue = {{ \"{}\" }} {}\n",
        "{(".repeat(200),
        "{()}".repeat(200),
        "{ NUMBER(1) }".repeat(200),
    );
    assert!(parser::parse(flat.as_str()).is_ok());
    assert!(parser::parse_runtime(flat.as_str()).is_ok());

    // A select's variant body keeps its enclosing placeable frame active.
    let mut select = "End".to_string();
    for _ in 0..65 {
        select = format!("{{ 1 ->\n    *[other] {select}\n}}");
    }
    let source = format!("value = {select}\n");
    for (_, errors) in [
        parser::parse(source.as_str()).unwrap_err(),
        parser::parse_runtime(source.as_str()).unwrap_err(),
    ] {
        assert!(errors.iter().any(|error| matches!(
            &error.kind,
            ErrorKind::NestingLimitExceeded { max_depth: 64 }
        )));
    }
}
