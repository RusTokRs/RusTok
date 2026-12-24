use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_marketplace_balance_ports::{
    MarketplaceLedgerCommandPort, MarketplaceLedgerReversalResponse,
    MarketplaceLedgerTransactionResponse, PostMarketplaceLedgerReversalInput,
    PostMarketplaceOrderLedgerInput,
};
use rustok_marketplace_commission_ports::{
    AssessMarketplaceOrderCommissionsInput, AssessMarketplaceOrderCommissionsResponse,
    MarketplaceCommissionCommandPort,
};
use thiserror::Error;
use uuid::Uuid;

const MAX_CHILD_IDEMPOTENCY_KEY_BYTES: usize = 191;
const COMMISSION_STAGE_SUFFIX: &str = ":commission:v1";
const LEDGER_STAGE_SUFFIX: &str = ":ledger:v1";
const LEDGER_REVERSAL_STAGE_SUFFIX: &str = ":ledger-reversal:v1";

pub use rustok_marketplace_ports::dto::*;
pub use rustok_marketplace_ports::ports::*;

#[derive(Debug, Error)]
pub enum MarketplaceFinancialOrchestrationError {
    #[error("marketplace financial context `{code}` failed: {message}")]
    Context {
        code: String,
        kind: PortErrorKind,
        message: String,
        retryable: bool,
    },
    #[error("marketplace commission stage `{code}` failed: {message}")]
    Commission {
        code: String,
        kind: PortErrorKind,
        message: String,
        retryable: bool,
    },
    #[error("marketplace ledger stage `{code}` failed: {message}")]
    Ledger {
        code: String,
        kind: PortErrorKind,
        message: String,
        retryable: bool,
    },
    #[error("marketplace financial orchestration validation failed: {0}")]
    Validation(String),
    #[error("marketplace financial orchestration invariant failed: {0}")]
    Invariant(String),
}

impl MarketplaceFinancialOrchestrationError {
    pub fn retryable(&self) -> bool {
        match self {
            Self::Context { retryable, .. }
            | Self::Commission { retryable, .. }
            | Self::Ledger { retryable, .. } => *retryable,
            Self::Validation(_) | Self::Invariant(_) => false,
        }
    }
}

pub type MarketplaceFinancialOrchestrationResult<T> =
    Result<T, MarketplaceFinancialOrchestrationError>;

/// Compose the root provider only at an owner/composition boundary.
pub fn in_process_marketplace_financial_provider_runtime(
    commission: Arc<dyn MarketplaceCommissionCommandPort>,
    ledger: Arc<dyn MarketplaceLedgerCommandPort>,
) -> MarketplaceFinancialProviderRuntime {
    MarketplaceFinancialProviderRuntime::new(Arc::new(
        MarketplaceFinancialOrchestrationService::new(commission, ledger),
    ))
}

impl From<MarketplaceFinancialOrchestrationError> for PortError {
    fn from(error: MarketplaceFinancialOrchestrationError) -> Self {
        use MarketplaceFinancialOrchestrationError::*;
        match error {
            Context {
                code,
                kind,
                retryable,
                ..
            } => Self::new(
                kind,
                code,
                "marketplace financial context rejected",
                retryable,
            ),
            Commission {
                code,
                kind,
                retryable,
                ..
            } => Self::new(kind, code, "marketplace commission stage failed", retryable),
            Ledger {
                code,
                kind,
                retryable,
                ..
            } => Self::new(kind, code, "marketplace ledger stage failed", retryable),
            Validation(message) => Self::validation("marketplace_financial.validation", message),
            Invariant(_) => Self::invariant_violation(
                "marketplace_financial.invariant",
                "marketplace financial evidence could not be verified",
            ),
        }
    }
}

pub struct MarketplaceFinancialOrchestrationService {
    commission_port: Arc<dyn MarketplaceCommissionCommandPort>,
    ledger_port: Arc<dyn MarketplaceLedgerCommandPort>,
}

impl MarketplaceFinancialOrchestrationService {
    pub fn new(
        commission_port: Arc<dyn MarketplaceCommissionCommandPort>,
        ledger_port: Arc<dyn MarketplaceLedgerCommandPort>,
    ) -> Self {
        Self {
            commission_port,
            ledger_port,
        }
    }

    pub async fn process_order(
        &self,
        context: PortContext,
        input: ProcessMarketplaceOrderFinancialsInput,
    ) -> MarketplaceFinancialOrchestrationResult<ProcessMarketplaceOrderFinancialsResponse> {
        context
            .require_policy(PortCallPolicy::write())
            .map_err(map_context_error)?;
        let tenant_id = validate_context(&context)?;
        validate_input(&input)?;
        let root_key = root_idempotency_key(&context)?;
        let commission_key = child_key(root_key, COMMISSION_STAGE_SUFFIX)?;
        let ledger_key = child_key(root_key, LEDGER_STAGE_SUFFIX)?;

        let commission = self
            .commission_port
            .assess_order(
                child_context(&context, commission_key),
                AssessMarketplaceOrderCommissionsInput {
                    order_id: input.order_id,
                    assessed_at: input.assessed_at,
                },
            )
            .await
            .map_err(map_commission_error)?;
        validate_commission_result(tenant_id, input.order_id, &commission)?;

        let ledger = self
            .ledger_port
            .post_order_commissions(
                child_context(&context, ledger_key),
                PostMarketplaceOrderLedgerInput {
                    order_id: input.order_id,
                    posted_at: input.posted_at,
                    expected_assessment_set_hash: Some(
                        rustok_marketplace_balance_ports::commission_assessment_set_hash(
                            &commission.assessments,
                        ),
                    ),
                    expected_currency_code: Some(
                        commission.assessments[0]
                            .currency_code
                            .trim()
                            .to_ascii_uppercase(),
                    ),
                },
            )
            .await
            .map_err(map_ledger_error)?;
        validate_ledger_result(tenant_id, input.order_id, &commission, &ledger)?;

        Ok(ProcessMarketplaceOrderFinancialsResponse {
            order_id: input.order_id,
            commission,
            ledger,
        })
    }

    pub async fn process_reversal(
        &self,
        context: PortContext,
        input: ProcessMarketplaceFinancialReversalInput,
    ) -> MarketplaceFinancialOrchestrationResult<ProcessMarketplaceFinancialReversalResponse> {
        context
            .require_policy(PortCallPolicy::write())
            .map_err(map_context_error)?;
        let tenant_id = validate_context(&context)?;
        validate_reversal_input(&input.reversal)?;
        let ledger_key = child_key(
            root_idempotency_key(&context)?,
            LEDGER_REVERSAL_STAGE_SUFFIX,
        )?;
        let expected = input.reversal.clone();
        let reversal = self
            .ledger_port
            .post_financial_reversal(child_context(&context, ledger_key), input.reversal)
            .await
            .map_err(map_ledger_error)?;
        validate_reversal_result(tenant_id, &expected, &reversal)?;
        Ok(ProcessMarketplaceFinancialReversalResponse {
            order_id: expected.order_id,
            reversal,
        })
    }
}

#[async_trait]
impl MarketplaceFinancialCommandPort for MarketplaceFinancialOrchestrationService {
    async fn process_order_financials(
        &self,
        context: PortContext,
        request: ProcessMarketplaceOrderFinancialsInput,
    ) -> Result<ProcessMarketplaceOrderFinancialsResponse, PortError> {
        self.process_order(context, request)
            .await
            .map_err(Into::into)
    }

    async fn process_financial_reversal(
        &self,
        context: PortContext,
        request: ProcessMarketplaceFinancialReversalInput,
    ) -> Result<ProcessMarketplaceFinancialReversalResponse, PortError> {
        self.process_reversal(context, request)
            .await
            .map_err(Into::into)
    }
}

fn root_idempotency_key(context: &PortContext) -> MarketplaceFinancialOrchestrationResult<&str> {
    context
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            MarketplaceFinancialOrchestrationError::Validation(
                "root idempotency key is required".to_string(),
            )
        })
}

fn validate_context(context: &PortContext) -> MarketplaceFinancialOrchestrationResult<Uuid> {
    let tenant = Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            MarketplaceFinancialOrchestrationError::Validation(
                "tenant_id must be a non-nil UUID".into(),
            )
        })?;
    if Uuid::parse_str(&context.actor.id)
        .ok()
        .is_none_or(|id| id.is_nil())
    {
        return Err(MarketplaceFinancialOrchestrationError::Validation(
            "actor_id must be a non-nil UUID".into(),
        ));
    }
    if context.correlation_id.trim().is_empty() {
        return Err(MarketplaceFinancialOrchestrationError::Validation(
            "correlation_id must not be empty".into(),
        ));
    }
    Ok(tenant)
}

fn validate_input(
    input: &ProcessMarketplaceOrderFinancialsInput,
) -> MarketplaceFinancialOrchestrationResult<()> {
    if input.order_id.is_nil() {
        return Err(MarketplaceFinancialOrchestrationError::Validation(
            "order_id must not be nil".to_string(),
        ));
    }
    if input.posted_at < input.assessed_at {
        return Err(MarketplaceFinancialOrchestrationError::Validation(
            "posted_at must not be earlier than assessed_at".to_string(),
        ));
    }
    Ok(())
}

fn validate_reversal_input(
    input: &PostMarketplaceLedgerReversalInput,
) -> MarketplaceFinancialOrchestrationResult<()> {
    rustok_marketplace_balance_ports::validate_reversal_request(input)
        .map_err(|error| MarketplaceFinancialOrchestrationError::Validation(error.message))?;
    Ok(())
}

fn child_key(root_key: &str, suffix: &str) -> MarketplaceFinancialOrchestrationResult<String> {
    let key = format!("{root_key}{suffix}");
    if key.len() > MAX_CHILD_IDEMPOTENCY_KEY_BYTES {
        return Err(MarketplaceFinancialOrchestrationError::Validation(format!(
            "root idempotency key is too long for child stage `{suffix}`"
        )));
    }
    Ok(key)
}

fn child_context(context: &PortContext, idempotency_key: String) -> PortContext {
    let mut child = context.clone().with_idempotency_key(idempotency_key);
    child.causation_id = Some(context.correlation_id.clone());
    child
}

fn validate_commission_result(
    tenant_id: Uuid,
    order_id: Uuid,
    commission: &AssessMarketplaceOrderCommissionsResponse,
) -> MarketplaceFinancialOrchestrationResult<()> {
    rustok_marketplace_commission_ports::validate_commission_assessment_response(
        tenant_id, order_id, commission,
    )
    .map_err(|error| MarketplaceFinancialOrchestrationError::Invariant(error.message))?;
    Ok(())
}

fn validate_ledger_result(
    tenant_id: Uuid,
    order_id: Uuid,
    commission: &AssessMarketplaceOrderCommissionsResponse,
    ledger: &MarketplaceLedgerTransactionResponse,
) -> MarketplaceFinancialOrchestrationResult<()> {
    if ledger.currency_code
        != commission.assessments[0]
            .currency_code
            .trim()
            .to_ascii_uppercase()
    {
        return Err(MarketplaceFinancialOrchestrationError::Invariant(
            "ledger currency differs from commission assessment currency".into(),
        ));
    }
    let hash =
        rustok_marketplace_balance_ports::commission_assessment_set_hash(&commission.assessments);
    rustok_marketplace_balance_ports::verify_ledger_assessment_postings(
        tenant_id, order_id, ledger, &hash,
    )
    .map_err(|error| MarketplaceFinancialOrchestrationError::Invariant(error.message))?;
    Ok(())
}

fn validate_reversal_result(
    tenant_id: Uuid,
    input: &PostMarketplaceLedgerReversalInput,
    reversal: &MarketplaceLedgerReversalResponse,
) -> MarketplaceFinancialOrchestrationResult<()> {
    rustok_marketplace_balance_ports::verify_ledger_reversal_response(tenant_id, input, reversal)
        .map_err(|error| MarketplaceFinancialOrchestrationError::Invariant(error.message))
}

fn map_context_error(error: PortError) -> MarketplaceFinancialOrchestrationError {
    MarketplaceFinancialOrchestrationError::Context {
        code: error.code,
        kind: error.kind,
        message: error.message,
        retryable: error.retryable,
    }
}

fn map_commission_error(error: PortError) -> MarketplaceFinancialOrchestrationError {
    MarketplaceFinancialOrchestrationError::Commission {
        code: error.code,
        kind: error.kind,
        message: error.message,
        retryable: error.retryable,
    }
}

fn map_ledger_error(error: PortError) -> MarketplaceFinancialOrchestrationError {
    MarketplaceFinancialOrchestrationError::Ledger {
        code: error.code,
        kind: error.kind,
        message: error.message,
        retryable: error.retryable,
    }
}
