/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_ui_i18n::{BundleBuildError, UiMessages};

const EN: &str = "title = Title\n";
const RU_FIRST: &str = "title = Первый\n";
const RU_DUPLICATE: &str = "title = Второй\n";
const BROKEN_DE: &str = "this is not valid fluent";
const OVERSIZED_DEFAULT: &str =
    "en-abcde-fghij-klmno-pqrst-uvwxy-zabcd-efghi-jklmn-opqrs-tuvwx-yzabc";

static MESSAGES: UiMessages = UiMessages::new(
    "en",
    &[
        ("en", EN),
        ("ru_RU", RU_FIRST),
        ("ru-RU", RU_DUPLICATE),
        ("!", EN),
        ("de", BROKEN_DE),
    ],
);
static MISSING_DEFAULT: UiMessages = UiMessages::new("fr", &[("en", EN)]);
static INVALID_DEFAULT: UiMessages = UiMessages::new("!", &[("en", EN)]);
static OVERSIZED_DEFAULT_MESSAGES: UiMessages = UiMessages::new(OVERSIZED_DEFAULT, &[("en", EN)]);

#[test]
fn lazy_initialization_retains_diagnostics_without_rebuilding_catalog() {
    let first_diagnostics = MESSAGES.initialization_diagnostics();
    assert_eq!(first_diagnostics.len(), 3);
    assert!(matches!(
        &first_diagnostics[0],
        BundleBuildError::DuplicateLocale { locale } if locale == "ru-RU"
    ));
    assert!(matches!(
        &first_diagnostics[1],
        BundleBuildError::InvalidLocale { locale, .. } if locale == "!"
    ));
    assert!(matches!(
        &first_diagnostics[2],
        BundleBuildError::FluentParse { locale, .. } if locale == "de"
    ));

    let diagnostics_ptr = first_diagnostics.as_ptr();
    let catalog = MESSAGES.fluent_catalog();
    let catalog_ptr = catalog as *const _;

    assert_eq!(catalog.len(), 2);
    assert!(catalog.contains_key("en"));
    assert!(catalog.contains_key("ru-RU"));
    assert_eq!(MESSAGES.t(Some("en"), "title", "fallback"), "Title");
    assert_eq!(MESSAGES.t(Some("ru-RU"), "title", "fallback"), "Первый");

    assert_eq!(
        MESSAGES.initialization_diagnostics().as_ptr(),
        diagnostics_ptr
    );
    assert_eq!(MESSAGES.fluent_catalog() as *const _, catalog_ptr);
}

#[test]
fn lazy_initialization_reports_missing_default_without_disabling_platform_fallback() {
    let diagnostics = MISSING_DEFAULT.initialization_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert!(matches!(
        &diagnostics[0],
        BundleBuildError::MissingDefaultLocale { locale } if locale == "fr"
    ));

    assert_eq!(MISSING_DEFAULT.t(None, "title", "fallback"), "Title");
    assert!(matches!(
        MISSING_DEFAULT.validate(),
        Err(BundleBuildError::MissingDefaultLocale { ref locale }) if locale == "fr"
    ));
}

#[test]
fn lazy_initialization_reports_invalid_default_without_disabling_platform_fallback() {
    let diagnostics = INVALID_DEFAULT.initialization_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert!(matches!(
        &diagnostics[0],
        BundleBuildError::InvalidDefaultLocale { locale, .. } if locale == "!"
    ));

    assert_eq!(INVALID_DEFAULT.t(None, "title", "fallback"), "Title");
    assert!(matches!(
        INVALID_DEFAULT.validate(),
        Err(BundleBuildError::InvalidDefaultLocale { ref locale, .. }) if locale == "!"
    ));
}

#[test]
fn lazy_initialization_keeps_oversized_default_diagnostics_bounded() {
    assert!(OVERSIZED_DEFAULT.len() > 64);

    let diagnostics = OVERSIZED_DEFAULT_MESSAGES.initialization_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    match &diagnostics[0] {
        BundleBuildError::LocaleTooLong { length, max_len } => {
            assert_eq!(*length, OVERSIZED_DEFAULT.len());
            assert_eq!(*max_len, 64);
        }
        other => panic!("expected LocaleTooLong, got {other:?}"),
    }
    assert!(!diagnostics[0].to_string().contains(OVERSIZED_DEFAULT));
    assert_eq!(
        OVERSIZED_DEFAULT_MESSAGES.t(None, "title", "fallback"),
        "Title"
    );
}

#[test]
fn ui_messages_remains_send_and_sync_with_cached_diagnostics() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<UiMessages>();
}

#[test]
fn tracing_subscribers_can_reenter_cached_diagnostic_access() {
    use rustok_ui_i18n::LazyUiMessages;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    struct OnEvent<F>(F);
    impl<F: Fn() + Send + Sync + 'static> Subscriber for OnEvent<F> {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, _: &Event<'_>) {
            (self.0)();
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    // Isolate the test in a worker so a regression fails with a timeout
    // instead of hanging the entire test process on a reentrant Once lock.
    let (done, result) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        const BUNDLES: &[(&str, &str)] = &[("en", EN), ("de", BROKEN_DE)];
        let eager = Arc::new(UiMessages::new("en", BUNDLES));
        let observed = Arc::new(AtomicUsize::new(0));
        let subscriber = OnEvent({
            let eager = Arc::clone(&eager);
            let observed = Arc::clone(&observed);
            move || {
                observed.fetch_add(1, Ordering::Relaxed);
                assert_eq!(eager.initialization_diagnostics().len(), 1);
                assert_eq!(eager.t(Some("en"), "title", "fallback"), "Title");
            }
        });
        tracing::subscriber::with_default(subscriber, || {
            // Other tests may have registered these callsites with a no-op
            // subscriber. Rebuild interest for this scoped subscriber so the
            // reentrancy assertion observes the diagnostic event deterministically.
            tracing::callsite::rebuild_interest_cache();
            assert_eq!(eager.initialization_diagnostics().len(), 1);
            assert_eq!(eager.initialization_diagnostics().len(), 1);
        });
        assert_eq!(observed.load(Ordering::Relaxed), 1);

        let lazy = Arc::new(LazyUiMessages::new("fr", BUNDLES));
        let observed = Arc::new(AtomicUsize::new(0));
        let subscriber = OnEvent({
            let lazy = Arc::clone(&lazy);
            let observed = Arc::clone(&observed);
            move || {
                observed.fetch_add(1, Ordering::Relaxed);
                assert_eq!(lazy.declaration_diagnostics().len(), 1);
                assert_eq!(lazy.t(Some("en"), "title", "fallback"), "Title");
            }
        });
        tracing::subscriber::with_default(subscriber, || {
            tracing::callsite::rebuild_interest_cache();
            assert_eq!(lazy.declaration_diagnostics().len(), 1);
            assert_eq!(lazy.declaration_diagnostics().len(), 1);
        });
        assert_eq!(observed.load(Ordering::Relaxed), 1);

        let lazy = Arc::new(LazyUiMessages::new("en", BUNDLES));
        let observed = Arc::new(AtomicUsize::new(0));
        let subscriber = OnEvent({
            let lazy = Arc::clone(&lazy);
            let observed = Arc::clone(&observed);
            move || {
                observed.fetch_add(1, Ordering::Relaxed);
                assert_eq!(lazy.loaded_bundle_diagnostics().count(), 1);
                assert_eq!(lazy.t(Some("de"), "title", "fallback"), "Title");
            }
        });
        tracing::subscriber::with_default(subscriber, || {
            tracing::callsite::rebuild_interest_cache();
            assert_eq!(lazy.t(Some("de"), "title", "fallback"), "Title");
            assert_eq!(lazy.t(Some("de"), "title", "fallback"), "Title");
        });
        assert_eq!(observed.load(Ordering::Relaxed), 1);
        done.send(()).unwrap();
    });
    result
        .recv_timeout(Duration::from_secs(10))
        .expect("diagnostic logging must not block reentrant reads");
    worker.join().unwrap();
}
