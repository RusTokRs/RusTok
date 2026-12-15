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
    writeln!(source, "node-{DEPTH:05} = {{ $name }}").expect("writing to a String cannot fail");

    let schemas = rustok_ui_i18n::extract_locale_entry_schemas("en", &source)
        .expect("deep acyclic graph must validate");
    assert!(
        schemas["node-00000"]
            .value
            .as_ref()
            .unwrap()
            .variables
            .contains("name")
    );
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
    assert_eq!(
        names("root"),
        ["left", "name", "right"]
            .map(str::to_string)
            .into_iter()
            .collect()
    );
    assert_eq!(
        schemas["root"].attributes["label"].variables,
        ["label", "suffix"]
            .map(str::to_string)
            .into_iter()
            .collect()
    );
    assert_eq!(
        names("after"),
        ["label", "left", "name", "right", "suffix"]
            .map(str::to_string)
            .into_iter()
            .collect()
    );

    let bundle = build_fluent_bundle("en", SOURCE).expect("shared acyclic dependencies are valid");
    let args = rustok_ui_i18n::fluent_args!(
        name = "External",
        left = "L",
        right = "R",
        label = "Label",
        suffix = "S"
    );
    let message = bundle.get_message("root").unwrap();
    let mut errors = Vec::new();
    let output = bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        output.replace(['\u{2068}', '\u{2069}'], ""),
        "External L External R External Local Inner"
    );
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

    let nested_calls =
        |count: usize| format!("{{ {}1{} }}", "NUMBER(".repeat(count), ")".repeat(count));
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

#[test]
fn expanding_variable_graph_is_bounded_across_admission_paths() {
    use rustok_ui_i18n::{
        LazyUiMessages, MAX_SCHEMA_EXPANSION_UNITS, UiMessages, build_fluent_bundle,
        extract_locale_entry_schemas, extract_locale_schemas,
    };
    use std::fmt::Write as _;

    fn chain(count: usize) -> String {
        let mut source = String::new();
        writeln!(source, "node-0000 = {{ $var-0000 }}").unwrap();
        for index in 1..count {
            writeln!(
                source,
                "node-{index:04} = {{ node-{:04} }} {{ $var-{index:04} }}",
                index - 1
            )
            .unwrap();
        }
        source
    }

    // A compact graph adds one distinct name per node, giving a quadratic
    // materialized schema. A smaller version remains fully supported.
    let small = chain(128);
    let schemas = extract_locale_entry_schemas("en", &small).unwrap();
    assert_eq!(
        schemas["node-0127"].value.as_ref().unwrap().variables.len(),
        128
    );
    assert!(build_fluent_bundle("en", &small).is_ok());

    // Each var-NNNN costs 72 units. A chain of n public patterns charges
    // 72 * n * (n + 1), including union work and retained public schemas.
    // Match the next-fluent checker/typegen boundary exactly.
    let at_limit = chain(482);
    assert!(extract_locale_entry_schemas("en", &at_limit).is_ok());
    assert!(build_fluent_bundle("en", &at_limit).is_ok());
    let over_limit = chain(483);
    assert!(matches!(
        extract_locale_entry_schemas("en", &over_limit),
        Err(BundleBuildError::SchemaExpansionLimit { .. })
    ));
    assert!(matches!(
        build_fluent_bundle("en", &over_limit),
        Err(BundleBuildError::SchemaExpansionLimit { .. })
    ));

    let large = chain(1_000);
    let entries = [("en", large.as_str())];
    let is_limit = |error: &BundleBuildError| {
        matches!(
            error,
            BundleBuildError::SchemaExpansionLimit { locale, max_units }
                if locale == "en" && *max_units == MAX_SCHEMA_EXPANSION_UNITS
        )
    };
    assert!(is_limit(
        &extract_locale_entry_schemas("en", &large).unwrap_err()
    ));
    assert!(is_limit(&extract_locale_schemas("en", &large).unwrap_err()));
    assert!(is_limit(&build_fluent_bundle("en", &large).err().unwrap()));
    assert!(is_limit(&try_build_fluent_catalog(&entries).err().unwrap()));
    let report = build_fluent_catalog_report(&entries);
    assert!(report.catalog().is_empty());
    assert_eq!(report.diagnostics().len(), 1);
    assert!(is_limit(&report.diagnostics()[0]));

    // The budget is local to the resource; later locales and later builds
    // still work. Leak only this generated source to exercise the static
    // catalog facade contracts.
    let large_static: &'static str = Box::leak(large.into_boxed_str());
    let bundles: &'static [(&str, &str)] =
        Box::leak(Box::new([("en", large_static), ("fr", "value = Safe\n")]));
    let eager = UiMessages::new("fr", bundles);
    let lazy = LazyUiMessages::new("fr", bundles);
    assert!(is_limit(&eager.validate().unwrap_err()));
    assert!(is_limit(&lazy.prepare().unwrap_err()));
    assert_eq!(eager.t(Some("en"), "value", "fallback"), "Safe");
    assert_eq!(lazy.t(Some("en"), "value", "fallback"), "Safe");
    assert!(eager.initialization_diagnostics().iter().any(is_limit));
    assert!(lazy.loaded_bundle_diagnostics().any(is_limit));
}

#[test]
fn repeated_references_do_not_repeat_schema_union_work() {
    use rustok_ui_i18n::extract_locale_entry_schemas;

    let names = (0..64)
        .map(|index| format!("{{ $var-{index} }}"))
        .collect::<Vec<_>>()
        .join(" ");
    let source = format!("base = {names}\nvalue = {}\n", "{ base }".repeat(10_000));
    let schemas = extract_locale_entry_schemas("en", &source).unwrap();
    assert_eq!(schemas["base"].value, schemas["value"].value);
    assert_eq!(schemas["value"].value.as_ref().unwrap().variables.len(), 64);
}

#[test]
fn oversized_ftl_resource_is_rejected_before_parsing() {
    use rustok_ui_i18n::{
        LazyUiMessages, MAX_FTL_RESOURCE_BYTES, UiMessages, build_fluent_bundle,
        extract_locale_entry_schemas, validate_catalog_schemas,
    };
    // A long valid comment keeps the parser boundary independent of the
    // runtime output and expanded schema limits. Count UTF-8, not characters.
    let prefix = "value = Safe\n# ";
    let at_limit = format!(
        "{prefix}{}",
        "a".repeat(MAX_FTL_RESOURCE_BYTES - prefix.len())
    );
    assert_eq!(at_limit.len(), MAX_FTL_RESOURCE_BYTES);
    assert!(build_fluent_bundle("en", &at_limit).is_ok());
    let oversized = format!("{at_limit}é");
    let expected = |error: &BundleBuildError| {
        matches!(
            error,
            BundleBuildError::ResourceTooLarge { locale, length, max_bytes }
                if locale == "en" && *length == MAX_FTL_RESOURCE_BYTES + 2
                    && *max_bytes == MAX_FTL_RESOURCE_BYTES
        )
    };
    assert!(expected(
        &build_fluent_bundle("en", &oversized).err().unwrap()
    ));
    assert!(expected(
        &extract_locale_entry_schemas("en", &oversized).unwrap_err()
    ));
    let entries = [("en", oversized.as_str()), ("fr", "value = Safe\n")];
    assert!(expected(&try_build_fluent_catalog(&entries).err().unwrap()));
    assert!(expected(
        &validate_catalog_schemas(&entries, "fr").unwrap_err()
    ));
    let report = build_fluent_catalog_report(&entries);
    assert!(report.catalog().contains_key("fr"));
    assert!(expected(&report.diagnostics()[0]));

    let source: &'static str = Box::leak(oversized.into_boxed_str());
    let bundles: &'static [(&str, &str)] =
        Box::leak(Box::new([("en", source), ("fr", "value = Safe\n")]));
    let eager = UiMessages::new("fr", bundles);
    let lazy = LazyUiMessages::new("fr", bundles);
    assert_eq!(eager.t(Some("en"), "value", "fallback"), "Safe");
    assert_eq!(lazy.t(Some("en"), "value", "fallback"), "Safe");
    assert!(lazy.loaded_bundle_diagnostics().any(expected));
}

#[test]
fn catalog_envelope_is_rejected_before_eager_or_lazy_admission() {
    use rustok_ui_i18n::{
        LazyUiMessages, MAX_CATALOG_DECLARATIONS, MAX_FTL_CATALOG_BYTES, MAX_FTL_RESOURCE_BYTES,
        UiMessages, validate_catalog_schemas,
    };
    let source: &'static str = Box::leak("x".repeat(MAX_FTL_RESOURCE_BYTES).into_boxed_str());
    let count = MAX_FTL_CATALOG_BYTES / MAX_FTL_RESOURCE_BYTES + 1;
    // Duplicate declarations still count towards the envelope. The same
    // source slice avoids allocating the aggregate size in this fixture.
    let bytes: &'static [(&str, &str)] = Box::leak(vec![("en", source); count].into_boxed_slice());
    let declarations: &'static [(&str, &str)] =
        Box::leak(vec![("en", "value = Safe\n"); MAX_CATALOG_DECLARATIONS + 1].into_boxed_slice());
    for (bundles, byte_limit) in [(bytes, true), (declarations, false)] {
        let expected = |error: &BundleBuildError| {
            if byte_limit {
                matches!(error, BundleBuildError::CatalogTooLarge { length, max_bytes }
                    if *length == count * MAX_FTL_RESOURCE_BYTES && *max_bytes == MAX_FTL_CATALOG_BYTES)
            } else {
                matches!(error, BundleBuildError::TooManyCatalogDeclarations { count, max_count }
                    if *count == MAX_CATALOG_DECLARATIONS + 1 && *max_count == MAX_CATALOG_DECLARATIONS)
            }
        };
        assert!(expected(&try_build_fluent_catalog(bundles).err().unwrap()));
        assert!(expected(
            &validate_catalog_schemas(bundles, "en").unwrap_err()
        ));
        let report = build_fluent_catalog_report(bundles);
        assert!(report.catalog().is_empty());
        assert_eq!(report.diagnostics().len(), 1);
        assert!(expected(&report.diagnostics()[0]));
        let eager = UiMessages::new("en", bundles);
        let lazy = LazyUiMessages::new("en", bundles);
        assert!(expected(&eager.validate().unwrap_err()));
        assert!(expected(&lazy.validate().unwrap_err()));
        assert_eq!(lazy.declared_locales().len(), 0);
        assert_eq!(eager.t(None, "value", "fallback"), "fallback");
        assert_eq!(lazy.t(None, "value", "fallback"), "fallback");
        assert!(expected(&eager.initialization_diagnostics()[0]));
        assert!(expected(&lazy.declaration_diagnostics()[0]));
    }
}

#[test]
fn parser_caps_combined_call_argument_count_in_both_modes() {
    use fluent_syntax::parser::{self, ErrorKind};

    let call = |count: usize| {
        let mut arguments = vec!["1".to_string(); count / 2];
        arguments.extend((count / 2..count).map(|i| format!("arg-{i}: 1")));
        format!("FUNC({})", arguments.join(", "))
    };
    let exact = format!("value = {{ {} }}\n", call(64));
    assert!(parser::parse(exact.as_str()).is_ok());
    assert!(parser::parse_runtime(exact.as_str()).is_ok());
    for source in [
        format!("value = {{ {} }}\nsafe = Safe\n", call(65)),
        format!(
            "value = Label\n    .detail = {{ {} }}\nsafe = Safe\n",
            call(65)
        ),
    ] {
        for (resource, errors) in [
            parser::parse(source.as_str()).unwrap_err(),
            parser::parse_runtime(source.as_str()).unwrap_err(),
        ] {
            assert!(errors.iter().any(|error| matches!(
                &error.kind,
                ErrorKind::TooManyCallArguments { max_count: 64 }
            )));
            assert!(resource.body.iter().any(|entry| matches!(
                entry, fluent_syntax::ast::Entry::Message(message) if message.id.name == "safe"
            )));
        }
    }
}

#[test]
fn malformed_unicode_escape_diagnostics_preserve_utf8_boundaries() {
    use fluent_syntax::parser::{self, ErrorKind};
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};

    for (escape, bad, expected) in [
        (r"\u12é", "é", "12é"),
        (r"\uЖ", "Ж", "Ж"),
        (r"\U01F🚀", "🚀", "01F🚀"),
        (r"\u12z", "z", "12z"),
    ] {
        for source in [
            format!("value = {{ \"{escape}\" }}\nsafe = Safe\n"),
            format!("value = Label\n    .detail = {{ \"{escape}\" }}\nsafe = Safe\n"),
        ] {
            for (resource, errors) in [
                parser::parse(source.as_str()).unwrap_err(),
                parser::parse_runtime(source.as_str()).unwrap_err(),
            ] {
                let error = errors
                    .iter()
                    .find(|error| matches!(&error.kind, ErrorKind::InvalidUnicodeEscapeSequence(_)))
                    .expect("specific Unicode diagnostic");
                assert_eq!(
                    error.kind,
                    ErrorKind::InvalidUnicodeEscapeSequence(expected.to_string())
                );
                assert_eq!(source.get(error.pos.clone()), Some(bad));
                assert!(resource.body.iter().any(|entry| matches!(
                    entry, fluent_syntax::ast::Entry::Message(message) if message.id.name == "safe"
                )));
            }
            assert!(matches!(
                build_fluent_bundle("en", &source),
                Err(BundleBuildError::FluentParse { errors, .. })
                    if errors.iter().any(|error| error.contains("InvalidUnicodeEscapeSequence"))
            ));
            assert!(matches!(
                extract_locale_entry_schemas("en", &source),
                Err(BundleBuildError::FluentParse { .. })
            ));
        }
    }

    let truncated = "value = { \"\\u12";
    for (_, errors) in [
        parser::parse(truncated).unwrap_err(),
        parser::parse_runtime(truncated).unwrap_err(),
    ] {
        let error = &errors[0];
        assert_eq!(
            error.kind,
            ErrorKind::InvalidUnicodeEscapeSequence("12".into())
        );
        assert_eq!(error.pos, truncated.len()..truncated.len());
    }

    // Owned parser input must obey the same boundary contract.
    let (_, errors) = parser::parse(String::from("value = { \"\\u12é\" }\n")).unwrap_err();
    assert_eq!(
        errors[0].kind,
        ErrorKind::InvalidUnicodeEscapeSequence("12é".into())
    );
}

#[test]
fn unicode_decoders_agree_on_valid_and_malformed_escapes() {
    use fluent_syntax::unicode::{unescape_unicode, unescape_unicode_to_string};
    use std::borrow::Cow;

    for (input, expected) in [
        ("Привет 🚀", "Привет 🚀"),
        (r"\u5bd2\U01F68A", "寒🚊"),
        (r#"a\{b\\c\"d"#, "a{b\\c\"d"),
        (r"\uD800\U110000", "��"),
        (r"\u12é", "�é"),
        (r"\U01F🚀tail", "�🚀tail"),
        (r"\u12", "�"),
        (r"\u", "�"),
        (r"\é!", "�!"),
        ("tail\\", "tail�"),
        (r"\u12\{", "�{"),
    ] {
        let mut written = String::new();
        unescape_unicode(&mut written, input).unwrap();
        assert_eq!(written, expected, "{input:?}");
        assert_eq!(unescape_unicode_to_string(input), expected, "{input:?}");
    }
    assert!(matches!(
        unescape_unicode_to_string("Привет 🚀"),
        Cow::Borrowed(_)
    ));

    // A writer refusal must propagate instead of continuing to decode.
    struct Reject;
    impl std::fmt::Write for Reject {
        fn write_str(&mut self, _: &str) -> std::fmt::Result {
            Err(std::fmt::Error)
        }
    }
    assert!(unescape_unicode(&mut Reject, r"\u5bd2").is_err());
}

#[test]
fn escaped_open_brace_is_consistent_in_interpolation_and_selectors() {
    use rustok_ui_i18n::{LazyUiMessages, UiMessages, build_fluent_bundle};

    const SOURCE: &str = r#"
value = { "\{" }
-term = { $text }
argument = { -term(text: "\{") }
choice = { "\{" ->
    [other] Wrong
   *[default] { "\{" }
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let raw = build_fluent_bundle("en", SOURCE).unwrap();
    for key in ["value", "argument", "choice"] {
        let message = raw.get_message(key).unwrap();
        let mut errors = Vec::new();
        let result = raw.format_pattern(message.value().unwrap(), None, &mut errors);
        assert!(errors.is_empty(), "{key}: {errors:?}");
        assert_eq!(result, "{", "{key}");
        for result in [
            eager.try_format(Some("en"), key, None),
            lazy.try_format(Some("en"), key, None),
            prepared.try_format(Some("en"), key, None),
        ] {
            assert_eq!(result.unwrap(), "{", "{key}");
        }
    }
}

#[test]
fn private_term_graphs_do_not_materialize_unused_caller_schemas() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    use std::fmt::Write as _;

    // Every term refers to the same public pattern. The old implementation
    // copied its 64-variable set into thousands of private term schemas,
    // exhausting the public schema budget without exporting a single name.
    let names = (0..64)
        .map(|index| format!("{{ $var-{index} }}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut source = format!("base = {names}\n");
    for index in 0..4_000 {
        writeln!(source, "-term-{index} = {{ base }}").unwrap();
    }
    source.push_str("public = { -term-0 }\n");
    let schemas = extract_locale_entry_schemas("en", &source).unwrap();
    assert_eq!(schemas.len(), 2);
    assert_eq!(schemas["base"].value.as_ref().unwrap().variables.len(), 64);
    assert!(
        schemas["public"]
            .value
            .as_ref()
            .unwrap()
            .variables
            .is_empty()
    );
    assert!(build_fluent_bundle("en", &source).is_ok());

    // Private nodes still participate in validation, even if unreachable from
    // public messages. An empty memo entry denotes validation, not omission.
    let missing = format!("{source}-unused = {{ absent }}\n");
    assert!(matches!(
        extract_locale_entry_schemas("en", &missing),
        Err(BundleBuildError::UnresolvedReference { .. })
    ));
    let cycle = format!("{source}-unused = {{ -unused }}\n");
    assert!(matches!(
        extract_locale_entry_schemas("en", &cycle),
        Err(BundleBuildError::CyclicReference { .. })
    ));
}

#[test]
fn dense_reference_graph_reuses_completed_dependencies_without_false_cycles() {
    use rustok_ui_i18n::extract_locale_entry_schemas;
    use std::fmt::Write as _;

    // Every node references all later nodes, including the common leaf.
    // Pending siblings are not active ancestors and must never be diagnosed
    // as cycles. The only public variable is shared by every branch.
    const NODES: usize = 180;
    let mut source = String::new();
    for index in 0..NODES {
        write!(source, "node-{index:03} =").unwrap();
        for target in index + 1..NODES {
            write!(source, " {{ node-{target:03} }}").unwrap();
        }
        writeln!(source, " {{ leaf }}").unwrap();
    }
    source.push_str("leaf = { $name }\n");
    let schemas = extract_locale_entry_schemas("en", &source).unwrap();
    assert_eq!(schemas.len(), NODES + 1);
    for entry in schemas.values() {
        assert_eq!(
            entry.value.as_ref().unwrap().variables,
            ["name".to_string()].into_iter().collect()
        );
    }

    let cycle = source.replace("leaf = { $name }", "leaf = { node-000 }");
    assert!(matches!(
        extract_locale_entry_schemas("en", &cycle),
        Err(BundleBuildError::CyclicReference { .. })
    ));
}
