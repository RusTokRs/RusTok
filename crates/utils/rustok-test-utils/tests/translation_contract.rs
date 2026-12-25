// The consuming crate owns this fictional provider, its cursor encoding,
// resource identities, request expectations and validation responses.
use std::{collections::BTreeSet, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActor, PortContext, PortError, TenantLocale};
use rustok_test_utils::{
    calls::{CallRecorder, ExpectedCalls},
    translation::{
        assert_change_cursor_replay, assert_change_cursor_replay_exact, assert_progress_facts,
        assert_trimmed_patch_text_bounds,
    },
};
use rustok_translation_targets::{
    FieldKey, ListTranslationResourcesRequest, MAX_TRANSLATION_RESOURCE_PAGE_SIZE, OpaqueCursor,
    OpaqueRevision, OwnerSlug, ReadTranslationResourceRequest, ResourceId, ResourceKind,
    TranslationApplicationReceipt, TranslationFieldPatch, TranslationPatchIssue,
    TranslationPatchIssueSeverity, TranslationPatchRequest, TranslationPatchValidation,
    TranslationResourceIdentity, TranslationResourceLifecycle, TranslationResourcePage,
    TranslationResourceSnapshot, TranslationTargetCapability, TranslationTargetChange,
    TranslationTargetChangePage, TranslationTargetChangesRequest, TranslationTargetProgressFacts,
    TranslationTargetProgressRequest, TranslationTargetProvider,
    TranslationTargetProviderDescriptor,
};

type ReadRequest = (PortContext, TranslationTargetChangesRequest);
type ReadResult = Result<TranslationTargetChangePage, PortError>;
type PatchRequest = (PortContext, TranslationPatchRequest);
type ValidationResult = Result<TranslationPatchValidation, PortError>;
type ApplyResult = Result<TranslationApplicationReceipt, PortError>;

type ProgressRequest = (PortContext, TranslationTargetProgressRequest);
type ProgressResult = Result<TranslationTargetProgressFacts, PortError>;

#[derive(Default)]
struct Observatory {
    changes: Option<CallRecorder<ReadRequest, ReadResult>>,
    validation: Option<CallRecorder<PatchRequest, ValidationResult>>,
    apply: Option<CallRecorder<PatchRequest, ApplyResult>>,
    progress: Option<CallRecorder<ProgressRequest, ProgressResult>>,
    descriptor_override: Option<TranslationTargetProviderDescriptor>,
    hold_changes: bool,
    block_changes: bool,
}

impl Observatory {
    fn read_only(changes: CallRecorder<ReadRequest, ReadResult>) -> Self {
        Self {
            changes: Some(changes),
            ..Self::default()
        }
    }
}

fn unsupported() -> PortError {
    PortError::unavailable(
        "fixture.unsupported",
        "operation not selected by the fixture",
    )
}

#[async_trait]
impl TranslationTargetProvider for Observatory {
    fn descriptor(&self) -> TranslationTargetProviderDescriptor {
        if let Some(descriptor) = &self.descriptor_override {
            return descriptor.clone();
        }
        TranslationTargetProviderDescriptor {
            owner_slug: OwnerSlug::new("observatory").unwrap(),
            resource_kind: ResourceKind::new("instrument_label").unwrap(),
            display_name: "Instrument label".into(),
            capabilities: BTreeSet::from([
                TranslationTargetCapability::ChangeCursor,
                TranslationTargetCapability::ValidatePatch,
                TranslationTargetCapability::ApplyPatch,
                TranslationTargetCapability::AggregateProgress,
            ]),
            read_permission_floor: BTreeSet::from(["observatory:read".into()]),
            apply_permission_floor: BTreeSet::from(["observatory:update".into()]),
        }
    }

    async fn list_resources(
        &self,
        _context: PortContext,
        _request: ListTranslationResourcesRequest,
    ) -> Result<TranslationResourcePage, PortError> {
        Err(unsupported())
    }

    async fn read_resource(
        &self,
        _context: PortContext,
        _request: ReadTranslationResourceRequest,
    ) -> Result<TranslationResourceSnapshot, PortError> {
        Err(unsupported())
    }

    async fn read_changes(
        &self,
        context: PortContext,
        request: TranslationTargetChangesRequest,
    ) -> ReadResult {
        let response = self
            .changes
            .as_ref()
            .ok_or_else(unsupported)?
            .take(&(context, request))
            .expect("unexpected fixture change request");
        if self.hold_changes {
            std::future::pending::<()>().await;
        }
        if self.block_changes {
            std::thread::sleep(Duration::from_millis(250));
        }
        response
    }

    async fn read_progress(
        &self,
        context: PortContext,
        request: TranslationTargetProgressRequest,
    ) -> ProgressResult {
        self.progress
            .as_ref()
            .ok_or_else(unsupported)?
            .take(&(context, request))
            .expect("unexpected fixture progress request")
    }

    async fn validate_patch(
        &self,
        context: PortContext,
        request: TranslationPatchRequest,
    ) -> ValidationResult {
        self.validation
            .as_ref()
            .ok_or_else(unsupported)?
            .take(&(context, request))
            .expect("unexpected fixture validation request")
    }

    async fn apply_patch(
        &self,
        context: PortContext,
        request: TranslationPatchRequest,
    ) -> ApplyResult {
        self.apply
            .as_ref()
            .ok_or_else(unsupported)?
            .take(&(context, request))
            .expect("unexpected fixture apply request")
    }
}

const SECRET: &str = "private-fixture-marker";

fn context() -> PortContext {
    PortContext::new(
        "00000000-0000-0000-0000-000000000001",
        PortActor::service("observatory"),
        "en",
        "fixture-correlation",
    )
    .with_deadline(Duration::from_secs(2))
    .with_idempotency_key("rejected-fixture-patch")
}

fn change(id: &str) -> TranslationTargetChange {
    TranslationTargetChange {
        identity: TranslationResourceIdentity {
            owner_slug: OwnerSlug::new("observatory").unwrap(),
            resource_kind: ResourceKind::new("instrument_label").unwrap(),
            resource_id: ResourceId::new(id).unwrap(),
            subresource_id: None,
        },
        resource_revision: OpaqueRevision::new("revision-1").unwrap(),
        lifecycle: TranslationResourceLifecycle::Active,
    }
}

fn cursor(value: Option<&str>) -> Option<OpaqueCursor> {
    value.map(|value| OpaqueCursor::new(value).unwrap())
}

fn read(after: Option<&str>, limit: u16) -> ReadRequest {
    (
        context(),
        TranslationTargetChangesRequest {
            after: cursor(after),
            limit,
        },
    )
}

fn page(changes: Vec<TranslationTargetChange>, next: Option<&str>) -> ReadResult {
    Ok(TranslationTargetChangePage {
        changes,
        next_cursor: cursor(next),
    })
}

fn replay_steps(reverse: bool) -> Vec<(ReadRequest, ReadResult)> {
    let wide = MAX_TRANSLATION_RESOURCE_PAGE_SIZE;
    let a = change(SECRET);
    let b = change("camera");
    let (first, second) = if reverse {
        (b.clone(), a.clone())
    } else {
        (a.clone(), b.clone())
    };
    vec![
        (read(None, wide), page(vec![a, b], Some("wide:2"))),
        (read(Some("wide:2"), wide), page(vec![], None)),
        (read(None, 1), page(vec![], Some("narrow:0"))),
        (
            read(Some("narrow:0"), 1),
            page(vec![first], Some("narrow:1")),
        ),
        (
            read(Some("narrow:1"), 1),
            page(vec![second], Some("narrow:2")),
        ),
        (read(Some("narrow:2"), 1), page(vec![], Some("narrow:2"))),
    ]
}

async fn fails_without_payload(
    task: impl std::future::Future<Output = Result<(), PortError>> + Send + 'static,
    expected: &str,
) {
    let panic = tokio::spawn(task)
        .await
        .expect_err("assertion unexpectedly passed");
    let payload = panic.into_panic();
    let message = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap();
    assert!(message.contains(expected));
    assert!(!message.contains(SECRET));
}

#[tokio::test]
async fn independent_provider_replays_sparse_and_terminal_checkpoints() {
    let calls = ExpectedCalls::new("read changes", replay_steps(false));
    let provider = Observatory::read_only(calls.recorder());
    assert_change_cursor_replay(&provider, context())
        .await
        .unwrap();
    calls.finish().unwrap();
}

#[tokio::test]
async fn replay_order_failure_does_not_dump_owner_data() {
    let calls = ExpectedCalls::new("read changes", replay_steps(true));
    let provider = Observatory::read_only(calls.recorder());
    fails_without_payload(
        async move { assert_change_cursor_replay(&provider, context()).await },
        "replay dropped, duplicated or reordered",
    )
    .await;
    calls.finish().unwrap();
}

#[tokio::test]
async fn nonempty_page_must_advance_and_cycles_fail() {
    let wide = MAX_TRANSLATION_RESOURCE_PAGE_SIZE;
    for (steps, expected) in [
        (
            vec![(read(None, wide), page(vec![change(SECRET)], None))],
            "must advance the checkpoint",
        ),
        (
            vec![
                (read(None, wide), page(vec![], Some("first"))),
                (read(Some("first"), wide), page(vec![], Some("second"))),
                (read(Some("second"), wide), page(vec![], Some("first"))),
            ],
            "change cursor cycled",
        ),
    ] {
        let calls = ExpectedCalls::new("read changes", steps);
        let provider = Observatory::read_only(calls.recorder());
        fails_without_payload(
            async move { assert_change_cursor_replay(&provider, context()).await },
            expected,
        )
        .await;
        calls.finish().unwrap();
    }
}

#[tokio::test]
async fn page_bounds_and_owner_scope_fail_without_resource_payload() {
    let wide = MAX_TRANSLATION_RESOURCE_PAGE_SIZE;
    let mut foreign = change("camera");
    foreign.identity.owner_slug = OwnerSlug::new(SECRET).unwrap();
    for (fixture, expected) in [
        (
            vec![change(SECRET); usize::from(wide) + 1],
            "exceeded the requested change page size",
        ),
        (vec![foreign], "unexpected change owner"),
    ] {
        let calls = ExpectedCalls::new(
            "read changes",
            [(read(None, wide), page(fixture, Some("cursor")))],
        );
        let provider = Observatory::read_only(calls.recorder());
        fails_without_payload(
            async move { assert_change_cursor_replay(&provider, context()).await },
            expected,
        )
        .await;
        calls.finish().unwrap();
    }
}

#[tokio::test]
async fn provider_failure_preserves_typed_error() {
    let error = PortError::timeout("fixture.timeout", "deadline expired");
    let calls = ExpectedCalls::new(
        "read changes",
        [(
            read(None, MAX_TRANSLATION_RESOURCE_PAGE_SIZE),
            Err(error.clone()),
        )],
    );
    let provider = Observatory::read_only(calls.recorder());
    assert_eq!(
        assert_change_cursor_replay(&provider, context())
            .await
            .unwrap_err(),
        error
    );
    calls.finish().unwrap();
}

fn patch(value: &str) -> TranslationPatchRequest {
    TranslationPatchRequest {
        identity: change("telescope").identity,
        source_locale: TenantLocale::new("en").unwrap(),
        target_locale: TenantLocale::new("fr").unwrap(),
        expected_resource_revision: OpaqueRevision::new("resource-1").unwrap(),
        expected_source_revision: OpaqueRevision::new("source-1").unwrap(),
        expected_target_revision: None,
        fields: vec![TranslationFieldPatch {
            key: FieldKey::new("label").unwrap(),
            value: value.into(),
            expected_source_hash: "source-hash".into(),
        }],
        proposal_id: "proposal".into(),
        approval_receipt_id: "approval".into(),
    }
}

fn accepted() -> ValidationResult {
    Ok(TranslationPatchValidation {
        accepted: true,
        issues: vec![],
    })
}

fn rejected(code: &str, severity: TranslationPatchIssueSeverity) -> ValidationResult {
    Ok(TranslationPatchValidation {
        accepted: false,
        issues: vec![TranslationPatchIssue {
            field: Some(FieldKey::new("label").unwrap()),
            severity,
            code: code.into(),
            message: SECRET.into(),
        }],
    })
}

#[tokio::test]
async fn caller_defined_field_checks_unicode_trim_and_apply_rejection() {
    for required in [true, false] {
        let validation = ExpectedCalls::new(
            "validate patch",
            [
                ((context(), patch("  éé  ")), accepted()),
                (
                    (context(), patch("  ")),
                    if required {
                        rejected(
                            "required_target_value_missing",
                            TranslationPatchIssueSeverity::Error,
                        )
                    } else {
                        accepted()
                    },
                ),
                (
                    (context(), patch("ééé")),
                    rejected(
                        "target_value_too_long",
                        TranslationPatchIssueSeverity::Error,
                    ),
                ),
            ],
        );
        let apply = ExpectedCalls::new(
            "apply patch",
            [(
                (context(), patch("ééé")),
                Err(if required {
                    PortError::validation("fixture.invalid", "target_value_too_long")
                } else {
                    PortError::validation("target_value_too_long", "fixture rejected the patch")
                }),
            )],
        );
        let provider = Observatory {
            changes: None,
            validation: Some(validation.recorder()),
            apply: Some(apply.recorder()),
            ..Observatory::default()
        };
        assert_trimmed_patch_text_bounds(
            &provider,
            context(),
            patch("initial"),
            "label",
            2,
            required,
        )
        .await
        .unwrap();
        validation.finish().unwrap();
        apply.finish().unwrap();
    }
}

#[tokio::test]
async fn malformed_validation_and_rejected_boundary_do_not_dump_provider_diagnostics() {
    for (result, expected) in [
        (
            rejected("fixture.warning", TranslationPatchIssueSeverity::Warning),
            "invalid boundary validation evidence",
        ),
        (
            rejected(
                "target_value_too_long",
                TranslationPatchIssueSeverity::Error,
            ),
            "padded value at the Unicode character limit was rejected",
        ),
    ] {
        let validation =
            ExpectedCalls::new("validate patch", [((context(), patch("  éé  ")), result)]);
        let provider = Observatory {
            changes: None,
            validation: Some(validation.recorder()),
            apply: None,
            ..Observatory::default()
        };
        fails_without_payload(
            async move {
                assert_trimmed_patch_text_bounds(
                    &provider,
                    context(),
                    patch("initial"),
                    "label",
                    2,
                    true,
                )
                .await
            },
            expected,
        )
        .await;
        validation.finish().unwrap();
    }
}

#[tokio::test]
async fn exact_replay_detects_identically_truncated_walks() {
    let actual = [change(SECRET), change("camera")];
    let calls = ExpectedCalls::new("read changes", replay_steps(false));
    let provider = Observatory::read_only(calls.recorder());
    assert_change_cursor_replay_exact(&provider, context(), &actual)
        .await
        .unwrap();
    calls.finish().unwrap();

    // Both page sizes omit the same third fact. Cross-walk equality alone
    // would pass even though the consumer's seeded journal is incomplete.
    let calls = ExpectedCalls::new("read changes", replay_steps(false));
    let provider = Observatory::read_only(calls.recorder());
    fails_without_payload(
        async move {
            assert_change_cursor_replay_exact(
                &provider,
                context(),
                &[change(SECRET), change("camera"), change("telescope")],
            )
            .await
        },
        "replay differs from the caller-supplied ordered journal",
    )
    .await;
    calls.finish().unwrap();
}

#[tokio::test]
async fn pending_and_late_provider_calls_cannot_claim_deadline_success() {
    for synchronous in [false, true] {
        let short = context().with_deadline(Duration::from_millis(100));
        let calls = ExpectedCalls::new(
            "read changes",
            [(
                (
                    short.clone(),
                    TranslationTargetChangesRequest {
                        after: None,
                        limit: MAX_TRANSLATION_RESOURCE_PAGE_SIZE,
                    },
                ),
                page(vec![change(SECRET), change("camera")], Some("next")),
            )],
        );
        let provider = Observatory {
            hold_changes: !synchronous,
            block_changes: synchronous,
            ..Observatory::read_only(calls.recorder())
        };
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            assert_change_cursor_replay(&provider, short),
        )
        .await
        .expect("fixture must bound each provider call");
        let error = result.unwrap_err();
        assert_eq!(error.kind, rustok_api::PortErrorKind::Timeout);
        assert_eq!(error.code, "test_utils.translation_deadline");
        assert!(!format!("{error:?}").contains(SECRET));
        calls.finish().unwrap();
    }
}

#[tokio::test]
async fn invalid_descriptor_and_missing_context_fail_before_provider_call() {
    let provider = Observatory::default();
    let mut invalid_context = context();
    invalid_context.deadline_ms = None;
    let error = assert_change_cursor_replay(&provider, invalid_context)
        .await
        .unwrap_err();
    assert_eq!(error.code, "port.deadline_required");

    let mut invalid_context = context();
    invalid_context.idempotency_key = None;
    let error = assert_trimmed_patch_text_bounds(
        &provider,
        invalid_context,
        patch("value"),
        "label",
        2,
        true,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "port.idempotency_key_required");

    let mut descriptor = provider.descriptor();
    descriptor.display_name = " ".into();
    descriptor.owner_slug = OwnerSlug::new(SECRET).unwrap();
    fails_without_payload(
        async move {
            assert_change_cursor_replay(
                &Observatory {
                    descriptor_override: Some(descriptor),
                    ..Observatory::default()
                },
                context(),
            )
            .await
        },
        "invalid Translation provider descriptor",
    )
    .await;
}

#[tokio::test]
async fn invalid_patch_identity_duplicate_fields_and_probe_budget_fail_before_calls() {
    let mut foreign = patch("value");
    foreign.identity.owner_slug = OwnerSlug::new(SECRET).unwrap();
    let mut duplicate = patch("value");
    duplicate.fields.push(duplicate.fields[0].clone());
    for (input, max, required, expected) in [
        (foreign, 2, true, "patch identity does not match"),
        (duplicate, 2, true, "invalid fixture patch request"),
        (
            patch("value"),
            usize::MAX,
            true,
            "fixture character limit overflow",
        ),
        (
            patch("value"),
            2_000_000,
            true,
            "fixture character probe exceeds byte budget",
        ),
        (
            patch("value"),
            0,
            true,
            "required field cannot have a zero character limit",
        ),
    ] {
        fails_without_payload(
            async move {
                assert_trimmed_patch_text_bounds(
                    &Observatory::default(),
                    context(),
                    input,
                    "label",
                    max,
                    required,
                )
                .await
            },
            expected,
        )
        .await;
    }
}

#[tokio::test]
async fn overlong_apply_rejection_requires_an_exact_issue_code_token() {
    for (error, expected) in [
        (
            PortError::validation(
                "fixture.invalid",
                format!("{SECRET} not_target_value_too_long"),
            ),
            "apply did not identify the overlong value",
        ),
        (
            PortError {
                retryable: true,
                ..PortError::validation("target_value_too_long", SECRET)
            },
            "apply validation rejection must not be retryable",
        ),
    ] {
        let validation = ExpectedCalls::new(
            "validate patch",
            [
                ((context(), patch("  éé  ")), accepted()),
                ((context(), patch("  ")), accepted()),
                (
                    (context(), patch("ééé")),
                    rejected(
                        "target_value_too_long",
                        TranslationPatchIssueSeverity::Error,
                    ),
                ),
            ],
        );
        let apply = ExpectedCalls::new("apply patch", [((context(), patch("ééé")), Err(error))]);
        let provider = Observatory {
            validation: Some(validation.recorder()),
            apply: Some(apply.recorder()),
            ..Observatory::default()
        };
        fails_without_payload(
            async move {
                assert_trimmed_patch_text_bounds(
                    &provider,
                    context(),
                    patch("initial"),
                    "label",
                    2,
                    false,
                )
                .await
            },
            expected,
        )
        .await;
        validation.finish().unwrap();
        apply.finish().unwrap();
    }
}

fn progress_request() -> TranslationTargetProgressRequest {
    TranslationTargetProgressRequest {
        source_locale: TenantLocale::new("en").unwrap(),
        target_locale: TenantLocale::new("fr").unwrap(),
    }
}

fn facts() -> TranslationTargetProgressFacts {
    TranslationTargetProgressFacts {
        required_units: 4,
        exact_required_units: 3,
        optional_units: 2,
        exact_optional_units: 1,
        resources: 2,
        complete_resources: 1,
        owner_change_cursor: cursor(Some(SECRET)),
    }
}

#[tokio::test]
async fn exact_progress_rejects_overflow_and_wrong_but_valid_counts() {
    let expected = facts();
    let calls = ExpectedCalls::new(
        "progress",
        [((context(), progress_request()), Ok(expected.clone()))],
    );
    let provider = Observatory {
        progress: Some(calls.recorder()),
        ..Observatory::default()
    };
    assert_progress_facts(&provider, context(), progress_request(), &expected)
        .await
        .unwrap();
    calls.finish().unwrap();

    let mut invalid = facts();
    invalid.exact_required_units = invalid.required_units + 1;
    let mut wrong = facts();
    wrong.complete_resources = 2;
    for (actual, expected_message) in [
        (invalid, "provider returned invalid progress facts"),
        (wrong, "progress differs from the caller-supplied facts"),
    ] {
        let calls = ExpectedCalls::new("progress", [((context(), progress_request()), Ok(actual))]);
        let provider = Observatory {
            progress: Some(calls.recorder()),
            ..Observatory::default()
        };
        fails_without_payload(
            async move {
                assert_progress_facts(&provider, context(), progress_request(), &facts()).await
            },
            expected_message,
        )
        .await;
        calls.finish().unwrap();
    }
}
