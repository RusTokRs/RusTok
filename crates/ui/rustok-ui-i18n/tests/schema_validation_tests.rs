/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_ui_i18n::error::{BundleBuildError, I18nError, MessageKeyError};
use rustok_ui_i18n::messages::{
    MAX_MESSAGE_KEY_LEN, UiMessages, extract_locale_schemas, validate_catalog_schemas,
    validate_message_key,
};

#[test]
fn schema_extraction_rejects_oversized_locale_before_parsing() {
    let oversized_locale = "a".repeat(65);
    let error = extract_locale_schemas(&oversized_locale, "valid = Valid\n")
        .expect_err("schema extraction must enforce the shared locale input bound");
    assert!(matches!(
        error,
        BundleBuildError::LocaleTooLong {
            length: 65,
            max_len: 64
        }
    ));
}

#[test]
fn schema_extraction_uses_canonical_locale_in_parse_diagnostics() {
    let error = extract_locale_schemas("en_US", "= invalid message\n")
        .expect_err("malformed Fluent source must return a parse diagnostic");
    assert!(matches!(
        error,
        BundleBuildError::FluentParse { locale, .. } if locale == "en-US"
    ));
}

#[test]
fn schema_validation_rejects_duplicate_normalized_locale_identities() {
    const FIRST: &str = "welcome = Hello, { $name }!\n";
    const SHADOW: &str = "welcome = Hello\n";

    let error = validate_catalog_schemas(&[("en_US", FIRST), ("en-US", SHADOW)], "en-US")
        .expect_err("normalized duplicate locale must not overwrite the first schema");
    assert!(matches!(error, BundleBuildError::DuplicateLocale { locale } if locale == "en-US"));
}

#[test]
fn schema_validation_normalizes_default_locale_before_lookup() {
    const EN: &str = "welcome = Hello, { $name }!\n";
    const RU: &str = "welcome = Привет, { $name }!\n";

    validate_catalog_schemas(&[("en_US", EN), ("ru", RU)], "en_US")
        .expect("default locale aliases must resolve to canonical catalog identity");
}

#[test]
fn default_locale_alias_matches_canonical_catalog_identity() {
    static MESSAGES: UiMessages = UiMessages::new("iw-IL", &[("he-IL", "hello = שלום\n")]);

    let prepared = MESSAGES
        .prepare()
        .expect("deprecated default alias must match the canonical catalog");
    assert_eq!(prepared.default_locale(), "he-IL");
    assert_eq!(prepared.t(Some("iw_IL"), "hello", "fallback"), "שלום");
}

#[test]
fn same_variables_across_locales_succeeds() {
    const EN: &str = "welcome = Welcome, { $name }!\n";
    const RU: &str = "welcome = Привет, { $name }!\n";

    let messages = UiMessages::new("en", &[("en", EN), ("ru", RU)]);
    let prepared = messages.prepare().expect("schema should match");
    assert_eq!(prepared.default_locale(), "en");
}

#[test]
fn different_variable_name_fails_with_schema_mismatch() {
    const EN: &str = "welcome = Welcome, { $name }!\n";
    const RU: &str = "welcome = Привет, { $user }!\n";

    let messages = UiMessages::new("en", &[("en", EN), ("ru", RU)]);
    let err = messages
        .prepare()
        .expect_err("should reject variable name mismatch");

    match err {
        BundleBuildError::MessageSchemaMismatch {
            locale,
            message,
            expected,
            actual,
        } => {
            assert_eq!(locale, "ru");
            assert_eq!(message, "welcome");
            assert_eq!(expected, vec!["name".to_string()]);
            assert_eq!(actual, vec!["user".to_string()]);
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }
}

#[test]
fn missing_variable_in_locale_fails_with_schema_mismatch() {
    const EN: &str = "invite = { $inviter } invited you to { $group }!\n";
    const RU: &str = "invite = Вас пригласили в { $group }!\n";

    let messages = UiMessages::new("en", &[("en", EN), ("ru", RU)]);
    let err = messages
        .prepare()
        .expect_err("should reject missing variable in ru");

    match err {
        BundleBuildError::MessageSchemaMismatch {
            locale,
            message,
            expected,
            actual,
        } => {
            assert_eq!(locale, "ru");
            assert_eq!(message, "invite");
            assert_eq!(expected, vec!["group".to_string(), "inviter".to_string()]);
            assert_eq!(actual, vec!["group".to_string()]);
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }
}

#[test]
fn extra_variable_in_locale_fails_with_schema_mismatch() {
    const EN: &str = "status = Online\n";
    const RU: &str = "status = В сети: { $time }\n";

    let messages = UiMessages::new("en", &[("en", EN), ("ru", RU)]);
    let err = messages
        .prepare()
        .expect_err("should reject extra variable in ru");

    match err {
        BundleBuildError::MessageSchemaMismatch {
            locale,
            message,
            expected,
            actual,
        } => {
            assert_eq!(locale, "ru");
            assert_eq!(message, "status");
            assert!(expected.is_empty());
            assert_eq!(actual, vec!["time".to_string()]);
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }
}

#[test]
fn variable_order_differs_is_accepted() {
    const EN: &str = "swap = { $first } and { $second }\n";
    const RU: &str = "swap = { $second } и { $first }\n";

    let messages = UiMessages::new("en", &[("en", EN), ("ru", RU)]);
    assert!(messages.prepare().is_ok());
}

#[test]
fn select_expression_with_same_variable_is_accepted() {
    const EN: &str = "items = { $count ->\n    [one] One item\n   *[other] { $count } items\n}\n";
    const RU: &str = "items = { $count ->\n    [one] { $count } товар\n    [few] { $count } товара\n   *[other] { $count } товаров\n}\n";

    let messages = UiMessages::new("en", &[("en", EN), ("ru", RU)]);
    assert!(messages.prepare().is_ok());
}

#[test]
fn extra_message_in_non_default_locale_fails() {
    const EN: &str = "msg-a = A\n";
    const RU: &str = "msg-a = А\nmsg-b = Б\n";

    let messages = UiMessages::new("en", &[("en", EN), ("ru", RU)]);
    let err = messages
        .prepare()
        .expect_err("should reject extra message in ru");

    match err {
        BundleBuildError::ExtraMessage { locale, message } => {
            assert_eq!(locale, "ru");
            assert_eq!(message, "msg-b");
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }
}

#[test]
fn missing_message_in_non_default_locale_is_accepted_for_fallback() {
    const EN: &str = "msg-a = A\nmsg-b = B\n";
    const RU: &str = "msg-a = А\n";

    let messages = UiMessages::new("en", &[("en", EN), ("ru", RU)]);
    let prepared = messages
        .prepare()
        .expect("missing message should be allowed for fallback");

    // "msg-a" resolves in ru
    assert_eq!(prepared.t(Some("ru"), "msg-a", "fallback"), "А");
    // "msg-b" falls back to en
    assert_eq!(prepared.t(Some("ru"), "msg-b", "fallback"), "B");
}

#[test]
fn multiple_locales_reports_correct_failing_locale() {
    const EN: &str = "greet = Hello, { $name }!\n";
    const ES: &str = "greet = Hola, { $name }!\n";
    const RU: &str = "greet = Привет, { $user }!\n";

    let messages = UiMessages::new("en", &[("en", EN), ("es", ES), ("ru", RU)]);
    let err = messages.prepare().expect_err("should report ru failure");

    match err {
        BundleBuildError::MessageSchemaMismatch { locale, .. } => {
            assert_eq!(locale, "ru");
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }
}

#[test]
fn canonical_default_locale_stored_permanently() {
    const EN: &str = "hello = Hello\n";

    // Pass un-normalized "en_US" as default locale
    let messages = UiMessages::new("en_US", &[("en-US", EN)]);
    let prepared = messages.prepare().expect("catalog should prepare");

    // Canonical tag "en-US" is stored
    assert_eq!(prepared.default_locale(), "en-US");

    // Lookups with variations resolve against canonical catalog
    assert_eq!(prepared.t(Some("en_US"), "hello", "fb"), "Hello");
    assert_eq!(prepared.t(Some("EN-us"), "hello", "fb"), "Hello");
    assert_eq!(prepared.t(Some("en-US"), "hello", "fb"), "Hello");
}

#[test]
fn message_key_validation_bounds_and_characters() {
    // 1. Valid keys
    assert!(validate_message_key("simple").is_ok());
    assert!(validate_message_key("with-hyphens").is_ok());
    assert!(validate_message_key("with.dots").is_ok());

    // 256 bytes key is accepted
    let key_256 = "a".repeat(MAX_MESSAGE_KEY_LEN);
    assert!(validate_message_key(&key_256).is_ok());

    // 2. Empty key rejected
    let err = validate_message_key("").expect_err("empty key should fail");
    match err {
        I18nError::InvalidMessageKey { reason, .. } => {
            assert_eq!(reason, MessageKeyError::Empty);
        }
        other => panic!("Unexpected: {other:?}"),
    }

    // 3. 257 bytes key rejected
    let key_257 = "a".repeat(MAX_MESSAGE_KEY_LEN + 1);
    let err = validate_message_key(&key_257).expect_err("257-byte key should fail");
    match err {
        I18nError::InvalidMessageKey { reason, .. } => {
            assert_eq!(
                reason,
                MessageKeyError::TooLong {
                    length: 257,
                    max_len: 256
                }
            );
        }
        other => panic!("Unexpected: {other:?}"),
    }

    // 4. 1 MB key rejected safely
    let key_1mb = "a".repeat(1024 * 1024);
    assert!(validate_message_key(&key_1mb).is_err());

    // 5. Control characters / NUL rejected
    let err_nul = validate_message_key("key\0with_nul").expect_err("NUL should fail");
    match err_nul {
        I18nError::InvalidMessageKey { reason, .. } => {
            assert_eq!(reason, MessageKeyError::InvalidCharacters);
        }
        other => panic!("Unexpected: {other:?}"),
    }

    let err_newline = validate_message_key("key\nwith_newline").expect_err("newline should fail");
    match err_newline {
        I18nError::InvalidMessageKey { reason, .. } => {
            assert_eq!(reason, MessageKeyError::InvalidCharacters);
        }
        other => panic!("Unexpected: {other:?}"),
    }
}

#[test]
fn lenient_lookup_with_invalid_or_missing_key_returns_fallback_cleanly() {
    const EN: &str = "hello = Hello\n";
    let messages = UiMessages::new("en", &[("en", EN)]);

    // Missing key returns fallback
    assert_eq!(
        messages.t(Some("en"), "non.existent.key", "Fallback"),
        "Fallback"
    );

    // Oversized key returns fallback safely without panic
    let oversized = "k.".repeat(200);
    assert_eq!(messages.t(Some("en"), &oversized, "Fallback"), "Fallback");

    // Empty key returns fallback
    assert_eq!(messages.t(Some("en"), "", "Fallback"), "Fallback");
}

#[test]
fn catalog_admission_rejects_unaddressable_message_and_attribute_ids() {
    use rustok_ui_i18n::{
        UiTranslator, build_fluent_bundle, build_fluent_catalog_report,
        extract_locale_entry_schemas,
    };

    let boundary = "a".repeat(MAX_MESSAGE_KEY_LEN);
    let oversized = "a".repeat(MAX_MESSAGE_KEY_LEN + 1);
    let valid = format!("{boundary} = Value\n    .{boundary} = Label\n");
    let report = build_fluent_catalog_report(&[("en", valid.as_str())]);
    assert!(report.is_clean());
    let translator = UiTranslator::new(report.catalog(), "en");
    assert_eq!(translator.t(Some("en"), &boundary, "fallback"), "Value");
    assert_eq!(
        translator.format_attribute(Some("en"), &boundary, &boundary, None, "fallback"),
        "Label"
    );

    for (source, is_attribute) in [
        (format!("{oversized} = Value\n"), false),
        (format!("message = Value\n    .{oversized} = Label\n"), true),
    ] {
        for error in [
            build_fluent_bundle("en", &source)
                .err()
                .expect("bundle must reject"),
            extract_locale_entry_schemas("en", &source).expect_err("schema must reject"),
            validate_catalog_schemas(&[("en", &source)], "en").expect_err("catalog must reject"),
        ] {
            assert!(matches!(
                &error,
                BundleBuildError::InvalidEntryIdentifier {
                    attribute, reason: MessageKeyError::TooLong { length, max_len }, ..
                } if attribute.is_some() == is_attribute
                    && *length == MAX_MESSAGE_KEY_LEN + 1 && *max_len == MAX_MESSAGE_KEY_LEN
            ));
            assert!(!error.to_string().contains(&oversized));
        }
        let report = build_fluent_catalog_report(&[("en", source.as_str())]);
        assert!(report.catalog().is_empty());
        assert_eq!(report.diagnostics().len(), 1);
    }
}

#[test]
fn rejected_identifiers_have_bounded_printable_diagnostics() {
    use rustok_ui_i18n::validate_message_attribute;

    let invalid = "field\n\u{001b}\u{202e}\0";
    for error in [
        validate_message_key(invalid).expect_err("invalid key"),
        validate_message_attribute(invalid).expect_err("invalid attribute"),
    ] {
        let identifier = match &error {
            I18nError::InvalidMessageKey { key, .. } => key,
            I18nError::InvalidMessageAttribute { attribute, .. } => attribute,
            other => panic!("unexpected error: {other:?}"),
        };
        assert!(identifier.starts_with("field"));
        assert!(
            identifier
                .bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        );
        assert!(!error.to_string().contains('\n'));
        assert!(!error.to_string().contains('\u{202e}'));
    }

    let oversized = "a".repeat(1024 * 1024);
    assert!(matches!(
        validate_message_attribute(&oversized),
        Err(I18nError::InvalidMessageAttribute { attribute, .. })
            if attribute.len() == 131 && attribute.ends_with("...")
    ));
    let messages = UiMessages::new("en", &[("en", "field = Field\n")]);
    assert_eq!(messages.t(Some("en"), &oversized, "fallback"), "fallback");
    assert_eq!(
        messages.format_attribute(Some("en"), &oversized, &oversized, None, "fallback"),
        "fallback"
    );
}

#[test]
fn subset_policy_allows_omitted_variables_without_weakening_the_default() {
    use rustok_ui_i18n::{
        LazyUiMessages, SchemaVariablePolicy, fluent_args, validate_catalog_schemas_with_policy,
    };

    const EN: &str = "base = { $name } { $group }\napp = { base }\nfield = Field\n    .label = { $caption } { $detail }\n    .hint = Hint\n";
    const RU: &str = "base = { $name }\napp = { base }\nfield = Поле\n    .label = { $caption }\n";
    const BUNDLES: &[(&str, &str)] = &[("en", EN), ("ru", RU)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let policy = SchemaVariablePolicy::AllowSubset;
    assert!(validate_catalog_schemas(BUNDLES, "en").is_err());
    assert!(eager.validate().is_err());
    assert!(lazy.prepare().is_err());

    validate_catalog_schemas_with_policy(BUNDLES, "en", policy).unwrap();
    eager.validate_with_schema_policy(policy).unwrap();
    lazy.validate_with_schema_policy(policy).unwrap();
    for prepared in [
        eager.prepare_with_schema_policy(policy).unwrap(),
        lazy.prepare_with_schema_policy(policy).unwrap(),
    ] {
        let args = fluent_args!(name = "Ada", group = "Team");
        let value = prepared.try_format(Some("ru"), "app", Some(&args)).unwrap();
        assert!(value.contains("Ada"));
        assert!(!value.contains("Team"));
        assert_eq!(
            prepared
                .try_format_attribute(Some("ru"), "field", "hint", None)
                .unwrap(),
            "Hint"
        );
    }
}

#[test]
fn subset_policy_rejects_new_variables_extra_patterns_and_invalid_graphs() {
    use rustok_ui_i18n::{SchemaVariablePolicy, validate_catalog_schemas_with_policy};

    const EN: &str = "base = { $name }\nfield = Field\n    .label = { $caption }\n";
    for ru in [
        "base = { $new }\n",
        "field = Field\n    .label = { $new }\n",
        "base = Text\nextra = Extra\n",
        "field = Field\n    .extra = Extra\n",
        "base = { missing }\n",
        "base = { base }\n",
    ] {
        assert!(
            validate_catalog_schemas_with_policy(
                &[("en", EN), ("ru", ru)],
                "en",
                SchemaVariablePolicy::AllowSubset,
            )
            .is_err(),
            "{ru}"
        );
    }
}
