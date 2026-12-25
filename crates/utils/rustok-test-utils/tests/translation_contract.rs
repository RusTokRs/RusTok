// The consuming crate owns this fictional provider, its cursor encoding,
// resource identities, request expectations and validation responses.
use std::{collections::BTreeSet, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActor, PortContext, PortError, TenantLocale};
use rustok_test_utils::{
    calls::{CallRecorder, ExpectedCalls},
    translation::{assert_change_cursor_replay, assert_trimmed_patch_text_bounds},
};
use rustok_translation_targets::{
    FieldKey, ListTranslationResourcesRequest, MAX_TRANSLATION_RESOURCE_PAGE_SIZE, OpaqueCursor,
    OpaqueRevision, OwnerSlug, ReadTranslationResourceRequest, ResourceId, ResourceKind,
    TranslationApplicationReceipt, TranslationFieldPatch, TranslationPatchIssue,
    TranslationPatchIssueSeverity, TranslationPatchRequest, TranslationPatchValidation,
    TranslationResourceIdentity, TranslationResourceLifecycle, TranslationResourcePage,
    TranslationResourceSnapshot, TranslationTargetCapability, TranslationTargetChange,
    TranslationTargetChangePage, TranslationTargetChangesRequest, TranslationTargetProvider,
    TranslationTargetProviderDescriptor,
};

type ReadRequest = (PortContext, TranslationTargetChangesRequest);
type ReadResult = Result<TranslationTargetChangePage, PortError>;
type PatchRequest = (PortContext, TranslationPatchRequest);
type ValidationResult = Result<TranslationPatchValidation, PortError>;
type ApplyResult = Result<TranslationApplicationReceipt, PortError>;

struct Observatory {
    changes: Option<CallRecorder<ReadRequest, ReadResult>>,
    validation: Option<CallRecorder<PatchRequest, ValidationResult>>,
    apply: Option<CallRecorder<PatchRequest, ApplyResult>>,
}

impl Observatory {
    fn read_only(changes: CallRecorder<ReadRequest, ReadResult>) -> Self {
        Self {
            changes: Some(changes),
            validation: None,
            apply: None,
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
        TranslationTargetProviderDescriptor {
            owner_slug: OwnerSlug::new("observatory").unwrap(),
            resource_kind: ResourceKind::new("instrument_label").unwrap(),
            display_name: "Instrument label".into(),
            capabilities: BTreeSet::from([
                TranslationTargetCapability::ChangeCursor,
                TranslationTargetCapability::ValidatePatch,
                TranslationTargetCapability::ApplyPatch,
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
        self.changes
            .as_ref()
            .ok_or_else(unsupported)?
            .take(&(context, request))
            .expect("unexpected fixture change request")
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
                Err(PortError::validation(
                    "fixture.invalid",
                    "target_value_too_long",
                )),
            )],
        );
        let provider = Observatory {
            changes: None,
            validation: Some(validation.recorder()),
            apply: Some(apply.recorder()),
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
