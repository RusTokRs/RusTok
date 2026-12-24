use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_marketplace::{
    MarketplaceFinancialOrchestrationError, MarketplaceFinancialOrchestrationService,
    ProcessMarketplaceFinancialReversalInput,
};
use rustok_marketplace_balance_ports::{
    MarketplaceLedgerCommandPort, MarketplaceLedgerReversalKind,
    MarketplaceLedgerReversalLineInput, MarketplaceLedgerReversalResponse,
    MarketplaceLedgerTransactionResponse, MarketplaceLedgerTransactionStatus,
    MarketplaceSellerBalanceBucket, PostMarketplaceLedgerReversalInput,
    PostMarketplaceOrderLedgerInput,
};
use rustok_marketplace_commission_ports::{
    AssessMarketplaceOrderCommissionsInput, AssessMarketplaceOrderCommissionsResponse,
    CreateMarketplaceCommissionRuleVersionInput, MarketplaceCommissionCommandPort,
    MarketplaceCommissionRuleResponse,
};
use uuid::Uuid;

#[tokio::test]
async fn reversal_orchestration_uses_stable_child_identity_and_skips_commission_stage() {
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    let source_id = Uuid::new_v4();
    let assessment_id = Uuid::new_v4();
    let now = Utc::now().fixed_offset();
    let commission = Arc::new(RejectingCommissionPort::default());
    let correlation_id = format!("reversal-orchestration-{}", Uuid::new_v4());
    let input = ProcessMarketplaceFinancialReversalInput {
        reversal: PostMarketplaceLedgerReversalInput {
            kind: MarketplaceLedgerReversalKind::Refund,
            source_id,
            order_id,
            currency_code: "USD".to_string(),
            reversed_at: now,
            lines: vec![MarketplaceLedgerReversalLineInput {
                assessment_id,
                allocation_id: Uuid::new_v4(),
                order_line_item_id: Uuid::new_v4(),
                seller_id: Uuid::new_v4(),
                commission_amount: 100,
                seller_amount: 900,
                seller_balance_bucket: MarketplaceSellerBalanceBucket::Pending,
            }],
            metadata: serde_json::json!({"normalized_by": "test"}),
        },
    };

    let ledger = Arc::new(CapturingReversalLedgerPort::new(reversal_response_for(
        tenant_id,
        &input.reversal,
    )));
    let service = MarketplaceFinancialOrchestrationService::new(commission.clone(), ledger.clone());

    let response = service
        .process_reversal(
            write_context(
                tenant_id,
                actor_id,
                correlation_id.as_str(),
                "refund-event:provider:evt-1",
            ),
            input.clone(),
        )
        .await
        .unwrap();

    assert_eq!(response.order_id, order_id);
    assert_eq!(response.reversal.source_id, source_id);
    assert_eq!(commission.call_count(), 0);
    let calls = ledger.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0.idempotency_key.as_deref(),
        Some("refund-event:provider:evt-1:ledger-reversal:v1")
    );
    assert_eq!(
        calls[0].0.causation_id.as_deref(),
        Some(correlation_id.as_str())
    );
    assert_eq!(calls[0].0.deadline_ms, Some(5_000));
    assert_eq!(calls[0].1, input.reversal);
}

#[tokio::test]
async fn mismatched_reversal_result_is_rejected_as_invariant_failure() {
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    let source_id = Uuid::new_v4();
    let now = Utc::now().fixed_offset();
    let commission = Arc::new(RejectingCommissionPort::default());
    let mut response = reversal_response(
        tenant_id,
        order_id,
        source_id,
        MarketplaceLedgerReversalKind::Chargeback,
        now,
        1_000,
    );
    response.total_amount = 999;
    let service = MarketplaceFinancialOrchestrationService::new(
        commission,
        Arc::new(CapturingReversalLedgerPort::new(response)),
    );

    let result = service
        .process_reversal(
            write_context(tenant_id, actor_id, "mismatch", "mismatch-reversal"),
            ProcessMarketplaceFinancialReversalInput {
                reversal: PostMarketplaceLedgerReversalInput {
                    kind: MarketplaceLedgerReversalKind::Chargeback,
                    source_id,
                    order_id,
                    currency_code: "USD".to_string(),
                    reversed_at: now,
                    lines: vec![MarketplaceLedgerReversalLineInput {
                        assessment_id: Uuid::new_v4(),
                        allocation_id: Uuid::new_v4(),
                        order_line_item_id: Uuid::new_v4(),
                        seller_id: Uuid::new_v4(),
                        commission_amount: 100,
                        seller_amount: 900,
                        seller_balance_bucket: MarketplaceSellerBalanceBucket::Pending,
                    }],
                    metadata: serde_json::json!({}),
                },
            },
        )
        .await;

    assert!(matches!(
        result,
        Err(MarketplaceFinancialOrchestrationError::Invariant(_))
    ));
}

#[tokio::test]
async fn reversal_orchestration_rejects_nil_tenant_or_identifiers() {
    let actor_id = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    let source_id = Uuid::new_v4();
    let now = Utc::now().fixed_offset();
    let commission = Arc::new(RejectingCommissionPort::default());
    let service = MarketplaceFinancialOrchestrationService::new(
        commission,
        Arc::new(CapturingReversalLedgerPort::new(reversal_response(
            Uuid::new_v4(),
            order_id,
            source_id,
            MarketplaceLedgerReversalKind::Refund,
            now,
            1_000,
        ))),
    );

    // Nil tenant_id rejected
    let nil_tenant_ctx = PortContext::new(
        Uuid::nil().to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        "nil-tenant-rev",
    )
    .with_deadline(std::time::Duration::from_secs(5))
    .with_idempotency_key("nil-tenant-rev-key");

    let err = service
        .process_reversal(
            nil_tenant_ctx,
            ProcessMarketplaceFinancialReversalInput {
                reversal: PostMarketplaceLedgerReversalInput {
                    kind: MarketplaceLedgerReversalKind::Refund,
                    source_id,
                    order_id,
                    currency_code: "USD".to_string(),
                    reversed_at: now,
                    lines: vec![MarketplaceLedgerReversalLineInput {
                        assessment_id: Uuid::new_v4(),
                        allocation_id: Uuid::new_v4(),
                        order_line_item_id: Uuid::new_v4(),
                        seller_id: Uuid::new_v4(),
                        commission_amount: 100,
                        seller_amount: 900,
                        seller_balance_bucket: MarketplaceSellerBalanceBucket::Pending,
                    }],
                    metadata: serde_json::json!({}),
                },
            },
        )
        .await;
    assert!(matches!(
        err,
        Err(MarketplaceFinancialOrchestrationError::Validation(msg)) if msg.contains("tenant_id")
    ));

    // Nil line id rejected
    let valid_ctx = write_context(Uuid::new_v4(), actor_id, "nil-line", "nil-line-key");
    let err = service
        .process_reversal(
            valid_ctx,
            ProcessMarketplaceFinancialReversalInput {
                reversal: PostMarketplaceLedgerReversalInput {
                    kind: MarketplaceLedgerReversalKind::Refund,
                    source_id,
                    order_id,
                    currency_code: "USD".to_string(),
                    reversed_at: now,
                    lines: vec![MarketplaceLedgerReversalLineInput {
                        assessment_id: Uuid::nil(),
                        allocation_id: Uuid::new_v4(),
                        order_line_item_id: Uuid::new_v4(),
                        seller_id: Uuid::new_v4(),
                        commission_amount: 100,
                        seller_amount: 900,
                        seller_balance_bucket: MarketplaceSellerBalanceBucket::Pending,
                    }],
                    metadata: serde_json::json!({}),
                },
            },
        )
        .await;
    assert!(matches!(
        err,
        Err(MarketplaceFinancialOrchestrationError::Validation(msg)) if msg.contains("reversal line ids")
    ));
}

fn reversal_response(
    tenant_id: Uuid,
    order_id: Uuid,
    source_id: Uuid,
    kind: MarketplaceLedgerReversalKind,
    posted_at: chrono::DateTime<chrono::FixedOffset>,
    total: i64,
) -> MarketplaceLedgerReversalResponse {
    let transaction_id = Uuid::new_v4();
    MarketplaceLedgerReversalResponse {
        id: Uuid::new_v4(),
        tenant_id,
        transaction_id,
        kind,
        source_id,
        order_id,
        currency_code: "USD".to_string(),
        total_amount: total,
        reversed_transaction_id: Uuid::new_v4(),
        reversed_at: posted_at,
        metadata: serde_json::json!({}),
        created_at: posted_at,
        transaction: MarketplaceLedgerTransactionResponse {
            id: transaction_id,
            tenant_id,
            source_kind: kind.source_kind().to_string(),
            source_id,
            order_id,
            currency_code: "USD".to_string(),
            debit_total_amount: 1_000,
            credit_total_amount: 1_000,
            status: MarketplaceLedgerTransactionStatus::Posted,
            posted_at,
            metadata: serde_json::json!({}),
            created_at: posted_at,
            entries: Vec::new(),
        },
        entries: Vec::new(),
    }
}

fn reversal_response_for(
    tenant: Uuid,
    input: &PostMarketplaceLedgerReversalInput,
) -> MarketplaceLedgerReversalResponse {
    use rustok_marketplace_balance_ports::{
        MarketplaceLedgerAccountCode as Account, MarketplaceLedgerEntryDirection as Direction,
        MarketplaceLedgerEntryResponse, MarketplaceLedgerReversalEntryResponse,
    };
    let total = input
        .lines
        .iter()
        .map(|line| line.commission_amount + line.seller_amount)
        .sum::<i64>();
    let mut response = reversal_response(
        tenant,
        input.order_id,
        input.source_id,
        input.kind,
        input.reversed_at,
        total,
    );
    response.transaction.debit_total_amount = total;
    response.transaction.credit_total_amount = total;
    response.currency_code = input.currency_code.trim().to_ascii_uppercase();
    response.transaction.currency_code = response.currency_code.clone();
    for line in &input.lines {
        for (account_code, direction, seller_id, amount, bucket) in [
            (
                Account::MarketplaceClearing,
                Direction::Credit,
                None,
                line.commission_amount + line.seller_amount,
                None,
            ),
            (
                Account::PlatformCommissionRevenue,
                Direction::Debit,
                None,
                line.commission_amount,
                None,
            ),
            (
                Account::SellerPayable,
                Direction::Debit,
                Some(line.seller_id),
                line.seller_amount,
                Some(line.seller_balance_bucket),
            ),
        ] {
            if amount == 0 {
                continue;
            }
            let entry = MarketplaceLedgerEntryResponse {
                id: Uuid::new_v4(),
                tenant_id: tenant,
                transaction_id: response.transaction_id,
                order_id: input.order_id,
                assessment_id: line.assessment_id,
                allocation_id: line.allocation_id,
                order_line_item_id: line.order_line_item_id,
                seller_id,
                account_code,
                direction,
                currency_code: response.currency_code.clone(),
                amount,
                metadata: serde_json::json!({}),
                created_at: input.reversed_at,
            };
            response.transaction.entries.push(entry.clone());
            response
                .entries
                .push(MarketplaceLedgerReversalEntryResponse {
                    entry,
                    reversed_entry_id: Uuid::new_v4(),
                    seller_balance_bucket: bucket,
                });
        }
    }
    response
}

#[tokio::test]
async fn exact_reversal_public_port_rejects_same_total_substitutions() {
    use rustok_marketplace_ports::validate_financial_reversal_response;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let request = ProcessMarketplaceFinancialReversalInput {
        reversal: PostMarketplaceLedgerReversalInput {
            kind: MarketplaceLedgerReversalKind::Refund,
            source_id: Uuid::new_v4(),
            order_id: Uuid::new_v4(),
            currency_code: " usd ".into(),
            reversed_at: Utc::now().fixed_offset(),
            lines: vec![MarketplaceLedgerReversalLineInput {
                assessment_id: Uuid::new_v4(),
                allocation_id: Uuid::new_v4(),
                order_line_item_id: Uuid::new_v4(),
                seller_id: Uuid::new_v4(),
                commission_amount: 100,
                seller_amount: 900,
                seller_balance_bucket: MarketplaceSellerBalanceBucket::Available,
            }],
            metadata: serde_json::json!({}),
        },
    };
    let good = reversal_response_for(tenant, &request.reversal);
    let mut substituted_seller = good.clone();
    substituted_seller.entries[2].entry.seller_id = Some(Uuid::new_v4());
    substituted_seller.transaction.entries[2] = substituted_seller.entries[2].entry.clone();
    let mut swapped_amount = good.clone();
    swapped_amount.entries[1].entry.amount += 1;
    swapped_amount.entries[2].entry.amount -= 1;
    swapped_amount.transaction.entries[1] = swapped_amount.entries[1].entry.clone();
    swapped_amount.transaction.entries[2] = swapped_amount.entries[2].entry.clone();
    let mut wrong_bucket = good.clone();
    wrong_bucket.entries[2].seller_balance_bucket = Some(MarketplaceSellerBalanceBucket::Paid);
    let mut duplicate_original = good.clone();
    duplicate_original.entries[1].reversed_entry_id =
        duplicate_original.entries[0].reversed_entry_id;
    let mut foreign = good.clone();
    foreign.tenant_id = Uuid::new_v4();
    let mut missing_link = good.clone();
    missing_link.entries.pop();
    let mut wrong_tx = good.clone();
    wrong_tx.transaction.entries[2].id = Uuid::new_v4();
    let provided = rustok_marketplace::in_process_marketplace_financial_provider_runtime(
        Arc::new(RejectingCommissionPort::default()),
        Arc::new(CapturingReversalLedgerPort::new(good)),
    );
    let accepted = provided
        .command_port()
        .process_financial_reversal(
            write_context(tenant, actor, "exact", "exact"),
            request.clone(),
        )
        .await
        .unwrap();
    validate_financial_reversal_response(tenant, &request, &accepted).unwrap();
    for bad in [
        substituted_seller,
        swapped_amount,
        wrong_bucket,
        duplicate_original,
        foreign,
        missing_link,
        wrong_tx,
    ] {
        let provider = rustok_marketplace::in_process_marketplace_financial_provider_runtime(
            Arc::new(RejectingCommissionPort::default()),
            Arc::new(CapturingReversalLedgerPort::new(bad)),
        );
        let error = provider
            .command_port()
            .process_financial_reversal(
                write_context(tenant, actor, "negative", "negative"),
                request.clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind, rustok_api::PortErrorKind::InvariantViolation);
        assert!(!error.retryable);
    }
}

fn write_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    correlation_id: &str,
    idempotency_key: &str,
) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        correlation_id,
    )
    .with_deadline(std::time::Duration::from_secs(5))
    .with_idempotency_key(idempotency_key)
}

#[derive(Default)]
struct RejectingCommissionPort {
    calls: Mutex<usize>,
}

impl RejectingCommissionPort {
    fn call_count(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

#[async_trait]
impl MarketplaceCommissionCommandPort for RejectingCommissionPort {
    async fn create_rule_version(
        &self,
        _context: PortContext,
        _request: CreateMarketplaceCommissionRuleVersionInput,
    ) -> Result<MarketplaceCommissionRuleResponse, PortError> {
        *self.calls.lock().unwrap() += 1;
        Err(PortError::validation(
            "test.unexpected_commission_call",
            "reversal orchestration must not invoke commission rule creation",
        ))
    }

    async fn assess_order(
        &self,
        _context: PortContext,
        _request: AssessMarketplaceOrderCommissionsInput,
    ) -> Result<AssessMarketplaceOrderCommissionsResponse, PortError> {
        *self.calls.lock().unwrap() += 1;
        Err(PortError::validation(
            "test.unexpected_commission_call",
            "reversal orchestration must not reassess commissions",
        ))
    }
}

struct CapturingReversalLedgerPort {
    response: MarketplaceLedgerReversalResponse,
    calls: Mutex<Vec<(PortContext, PostMarketplaceLedgerReversalInput)>>,
}

impl CapturingReversalLedgerPort {
    fn new(response: MarketplaceLedgerReversalResponse) -> Self {
        Self {
            response,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(PortContext, PostMarketplaceLedgerReversalInput)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl MarketplaceLedgerCommandPort for CapturingReversalLedgerPort {
    async fn post_order_commissions(
        &self,
        _context: PortContext,
        _request: PostMarketplaceOrderLedgerInput,
    ) -> Result<MarketplaceLedgerTransactionResponse, PortError> {
        Err(PortError::validation(
            "test.unexpected_order_posting",
            "reversal orchestration must not post order commissions",
        ))
    }

    async fn post_financial_reversal(
        &self,
        context: PortContext,
        request: PostMarketplaceLedgerReversalInput,
    ) -> Result<MarketplaceLedgerReversalResponse, PortError> {
        self.calls.lock().unwrap().push((context, request));
        Ok(self.response.clone())
    }
}
