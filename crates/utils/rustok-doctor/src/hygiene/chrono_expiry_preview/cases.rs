use std::path::Path;

use super::*;

const INSTALLER: &str = "crates/utils/rustok-installer-persistence/src/persistence.rs";
const SESSION: &str = "apps/server/src/services/auth_lifecycle.rs";
const ALLOY: &str = "crates/modules/alloy/src/model/test_run.rs";
const PAYMENT: &str = "crates/modules/rustok-payment/src/services/provider_event.rs";
const MODERATION: &str = "crates/modules/rustok-moderation/src/application.rs";
const COMMERCE: &str = "crates/modules/rustok-commerce/src/services/return_completion_operation.rs";

macro_rules! repo_source {
    ($path:literal) => {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../", $path))
    };
}

fn compare(
    path: &str,
    source: &str,
    implementation: Option<&str>,
    method: &str,
    expected: Option<(&str, Origin)>,
) {
    let evidence = observe(source, implementation, method).expect("reviewed owner");
    let actual: Vec<_> = evidence
        .iter()
        .map(|e| (&source[e.range.clone()], e.origin))
        .collect();
    assert_eq!(
        actual,
        expected.into_iter().collect::<Vec<_>>(),
        "{path}: {method}"
    );
    let (legacy, parse_failed) =
        crate::hygiene::scan_crate_source_with_status(Path::new(path), source, &Default::default());
    assert!(parse_failed.is_none(), "{path}");
    for witness in evidence {
        let line = source.as_bytes()[..witness.range.start]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1;
        assert!(
            !legacy.iter().any(|finding| finding.line == line),
            "{path}:{line}"
        );
    }
}

#[test]
fn chrono_expiry_replay_recovers_both_misses_without_flagging_the_repairs() {
    let installer = |expiry| {
        format!(
            r#"
use chrono::Utc;
async fn acquire_lock_in_transaction(ttl: chrono::Duration) -> Result<(), Error> {{
    let now = Utc::now();
    check_lock(now).await?;
    active.lock_expires_at = Set(Some({expiry}));
    Ok(())
}}"#
        )
    };
    compare(
        INSTALLER,
        &installer("now + ttl"),
        None,
        "acquire_lock_in_transaction",
        Some(("now + ttl", Origin::ClockWithSuppliedDuration)),
    ); // dacf2eea:383
    compare(
        INSTALLER,
        &installer("now.checked_add_signed(ttl).ok_or(Error)?"),
        None,
        "acquire_lock_in_transaction",
        None,
    ); // d72a5cde:381; repaired add, surrounding binding elided

    let session = |body| {
        format!(
            r#"
use chrono::{{Duration, Utc}};
impl AuthLifecycleService {{
    fn session_expiration(now: chrono::DateTime<Utc>, ttl_seconds: u64) -> Result<chrono::DateTime<Utc>, Error> {{
        let ttl = Duration::try_seconds(i64::try_from(ttl_seconds)?).ok_or(Error)?;
        {body}
    }}
}}"#
        )
    };
    compare(
        SESSION,
        &session(
            r#"
        let expires_at = now.checked_add_signed(ttl).ok_or(Error)?;
        Ok(expires_at.min(now + Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS)))
    "#,
        ),
        Some("AuthLifecycleService"),
        "session_expiration",
        Some((
            "now + Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS)",
            Origin::SuppliedDate,
        )),
    ); // bca48931:1348
    compare(
        SESSION,
        &session(
            r#"
        let bounded_ttl = ttl.min(Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS));
        now.checked_add_signed(bounded_ttl).ok_or(Error)
    "#,
        ),
        Some("AuthLifecycleService"),
        "session_expiration",
        None,
    ); // 8f7bcd77:1349
}

#[test]
fn chrono_expiry_replay_distinguishes_the_alloy_api_from_local_clock_controls() {
    compare(
        ALLOY,
        repo_source!("crates/modules/alloy/src/model/test_run.rs"),
        None,
        "test_run_lease_expires_at",
        Some((
            "now + Duration::seconds(TEST_RUN_LEASE_SECONDS)",
            Origin::SuppliedDate,
        )),
    );
    let payment = repo_source!("crates/modules/rustok-payment/src/services/provider_event.rs");
    for method in ["claim_processing", "claim_dead_letter_replay"] {
        compare(
            PAYMENT,
            payment,
            Some("PaymentProviderEventJournal"),
            method,
            None,
        );
    }
    let moderation = repo_source!("crates/modules/rustok-moderation/src/application.rs");
    for method in ["claim_application_operation", "mark_application_retryable"] {
        compare(
            MODERATION,
            moderation,
            Some("ModerationService"),
            method,
            None,
        );
    }
    compare(
        COMMERCE,
        repo_source!("crates/modules/rustok-commerce/src/services/return_completion_operation.rs"),
        Some("ReturnCompletionOperationJournal"),
        "claim_execution",
        None,
    );
    compare(
        INSTALLER,
        repo_source!("crates/utils/rustok-installer-persistence/src/persistence.rs"),
        None,
        "acquire_lock_in_transaction",
        None,
    );
}

#[test]
fn chrono_expiry_replay_does_not_cross_shadowing_or_infer_custom_dates() {
    let f = |input, body| {
        format!(
            r#"
use chrono::{{DateTime, Duration, Utc}};
fn expiry({input}) -> Result<DateTime<Utc>, Error> {{
    {body}
}}"#
        )
    };
    for (input, body) in [
        (
            "now: DateTime<Utc>",
            "let now = Utc::now(); Ok(now + Duration::seconds(60))",
        ),
        ("now: OtherDate", "Ok(now + Duration::seconds(60))"),
        (
            "now: DateTime<Utc>",
            "let deferred = || now + Duration::seconds(60); Ok(now)",
        ),
        ("now: DateTime<Utc>", "Ok(now + Duration::seconds(0))"),
        (
            "now: DateTime<Utc>",
            "if now > limit { return Err(Error); } Ok(now + Duration::seconds(60))",
        ),
        (
            "ttl: Duration",
            "let now = Utc::now(); let ttl = ttl.min(limit); Ok(now + ttl)",
        ),
        (
            "ttl: Duration",
            "let now = Utc::now(); if ttl > limit { return Err(Error); } Ok(now + ttl)",
        ),
    ] {
        let source = f(input, body);
        assert_eq!(observe(&source, None, "expiry"), Ok(Vec::new()), "{source}");
    }
    let source = "use fake::{DateTime, Duration, Utc}; fn expiry(now: DateTime<Utc>) { now + Duration::seconds(60) }";
    assert_eq!(observe(source, None, "expiry"), Ok(Vec::new()));
}

#[test]
#[ignore = "requires locally available historical Git objects"]
fn chrono_expiry_replay_exact_historical_blobs() {
    let read = |rev: &str, path: &str| {
        let result = std::process::Command::new("git")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["show", &format!("{rev}:{path}")])
            .output()
            .expect("run git show");
        assert!(result.status.success(), "git show {rev}:{path} failed");
        String::from_utf8(result.stdout).expect("UTF-8 source")
    };
    for (revision, expected) in [
        (
            "dacf2eea94d4478b61a5ee90cc4b11ed7e9750cf",
            Some(("now + ttl", Origin::ClockWithSuppliedDuration)),
        ),
        ("d72a5cde8ab2bdf217eefff086d8569c371996cc", None),
    ] {
        compare(
            INSTALLER,
            &read(revision, INSTALLER),
            None,
            "acquire_lock_in_transaction",
            expected,
        );
    }
    for (revision, expected) in [
        (
            "bca4893178e9e17a644b520434f0243df2884f39",
            Some((
                "now + Duration::days(sessions::SESSION_ABSOLUTE_LIFETIME_DAYS)",
                Origin::SuppliedDate,
            )),
        ),
        ("8f7bcd774030faa531a25344271f7a0710820dcf", None),
    ] {
        compare(
            SESSION,
            &read(revision, SESSION),
            Some("AuthLifecycleService"),
            "session_expiration",
            expected,
        );
    }
}
