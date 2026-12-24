use rustok_test_utils::calls::ExpectedCalls;
use std::time::Duration;
use uuid::Uuid;

#[test]
fn unexpected_and_unused_calls_cannot_be_hidden_by_a_successful_status() {
    let expectations = ExpectedCalls::new("fixture port", [("SYNTHETIC_SECRET", true)]);
    let error = expectations.recorder().take(&"unmatched").unwrap_err();
    assert!(!error.to_string().contains("SYNTHETIC_SECRET"));
    let error = expectations.finish().unwrap_err();
    assert!(error.to_string().contains("1 unused required call"));
    assert!(error.to_string().contains("1 unexpected call"));
}

#[test]
#[should_panic(expected = "1 unused required call")]
fn dropping_owner_detects_unconsumed_expectations() {
    let _expectations = ExpectedCalls::new("fixture port", [(1, true)]);
}

#[tokio::test(start_paused = true)]
async fn isolated_recorders_model_timeout_cancellation_and_stable_retry_identity() {
    let operation_id = Uuid::new_v4();
    let first = ExpectedCalls::new(
        "first client",
        [
            (operation_id, Duration::from_secs(5)),
            (operation_id, Duration::ZERO),
        ],
    );
    let second = ExpectedCalls::new("second client", [(operation_id, 7)]);
    let first_recorder = first.recorder();
    let second_recorder = second.recorder();
    let (timed_out, independent) = tokio::join!(
        tokio::time::timeout(Duration::from_secs(1), async {
            let delay = first_recorder.take(&operation_id).unwrap();
            tokio::time::sleep(delay).await;
        }),
        async { second_recorder.take(&operation_id).unwrap() },
    );
    assert!(timed_out.is_err());
    assert_eq!(independent, 7);
    let retry = first_recorder.clone().take(&operation_id).unwrap();
    assert!(retry.is_zero());
    first.finish().unwrap();
    second.finish().unwrap();
}
