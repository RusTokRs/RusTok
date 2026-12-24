use std::sync::Arc;

use rustok_core::events::TransactionalEventBus;
use rustok_marketplace::{
    MarketplaceFinancialCommandPort, MarketplaceFinancialOrchestrationService,
};
use rustok_marketplace_allocation_ports::MarketplaceAllocationCommandPort;
use rustok_marketplace_balance_ports::{MarketplaceLedgerCommandPort, MarketplaceLedgerRuntime};
use rustok_marketplace_commission_ports::MarketplaceCommissionCommandPort;
use rustok_payment::PaymentProviderEventObservers;
use sea_orm::DatabaseConnection;

use super::{
    MarketplaceFinancialOperatorService, MarketplacePaidEventInboxService,
    MarketplaceProviderReversalBackfillService, MarketplaceProviderReversalEventAdapter,
    MarketplaceReversalEventInboxService, MarketplaceReversalOperatorService,
};

/// Host-composed marketplace financial capability shared by HTTP, GraphQL,
/// event listeners, provider-event adapters, and background recovery workers.
#[derive(Clone)]
pub struct MarketplaceFinancialRuntime {
    ledger_port: Arc<dyn MarketplaceLedgerCommandPort>,
    ledger_runtime: Option<MarketplaceLedgerRuntime>,
    financial_port: Option<Arc<dyn MarketplaceFinancialCommandPort>>,
    allocation_port: Option<Arc<dyn MarketplaceAllocationCommandPort>>,
    commission_port: Option<Arc<dyn MarketplaceCommissionCommandPort>>,
}

impl MarketplaceFinancialRuntime {
    pub fn new(ledger_port: Arc<dyn MarketplaceLedgerCommandPort>) -> Self {
        Self {
            ledger_port,
            ledger_runtime: None,
            financial_port: None,
            allocation_port: None,
            commission_port: None,
        }
    }

    pub fn with_financial_port(
        mut self,
        financial_port: Arc<dyn MarketplaceFinancialCommandPort>,
    ) -> Self {
        self.financial_port = Some(financial_port);
        self
    }

    /// Compose the exact selected checkout and financial participants once.
    pub fn from_selected_ports(
        allocation: Arc<dyn MarketplaceAllocationCommandPort>,
        commission: Arc<dyn MarketplaceCommissionCommandPort>,
        ledger: Arc<dyn MarketplaceLedgerCommandPort>,
    ) -> Self {
        let financial = Arc::new(MarketplaceFinancialOrchestrationService::new(
            commission.clone(),
            ledger.clone(),
        ));
        Self {
            ledger_port: ledger,
            ledger_runtime: None,
            financial_port: Some(financial),
            allocation_port: Some(allocation),
            commission_port: Some(commission),
        }
    }

    /// Preserve the selected Ledger pair for directories and Payout consumers.
    pub fn from_selected_ledger_runtime(
        allocation: Arc<dyn MarketplaceAllocationCommandPort>,
        commission: Arc<dyn MarketplaceCommissionCommandPort>,
        ledger: MarketplaceLedgerRuntime,
    ) -> Self {
        let mut runtime = Self::from_selected_ports(allocation, commission, ledger.command_port());
        runtime.ledger_runtime = Some(ledger);
        runtime
    }

    pub fn ledger_runtime(&self) -> Option<MarketplaceLedgerRuntime> {
        self.ledger_runtime.clone()
    }

    pub(crate) fn bind_checkout(
        &self,
        mut pipeline: crate::CheckoutStagePipeline,
    ) -> crate::CheckoutStagePipeline {
        if let Some(port) = &self.allocation_port {
            pipeline = pipeline.with_marketplace_allocation_port(port.clone());
        }
        if let Some(port) = &self.commission_port {
            pipeline = pipeline.with_marketplace_commission_port(port.clone());
        }
        pipeline.with_marketplace_ledger_port(self.ledger_port())
    }

    #[cfg(test)]
    pub fn in_process(db: DatabaseConnection) -> Self {
        let allocation =
            rustok_marketplace_allocation::in_process_marketplace_allocation_runtime(db.clone());
        let commission = Arc::new(
            rustok_marketplace_commission::MarketplaceCommissionService::new(
                db.clone(),
                allocation.read_port(),
            ),
        );
        let ledger = Arc::new(rustok_marketplace_balance::MarketplaceLedgerService::new(
            db,
            commission.clone(),
        ));
        Self::from_selected_ports(allocation.command_port(), commission, ledger)
    }

    pub fn ledger_port(&self) -> Arc<dyn MarketplaceLedgerCommandPort> {
        self.ledger_port.clone()
    }

    pub fn financial_port(&self) -> Arc<dyn MarketplaceFinancialCommandPort> {
        // INVARIANT: In-process and host-composed reversal workflows require MarketplaceFinancialCommandPort.
        self.financial_port
            .clone()
            .expect("MarketplaceFinancialCommandPort must be host-composed for reversal workflows")
    }

    pub fn paid_event_inbox(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> MarketplacePaidEventInboxService {
        MarketplacePaidEventInboxService::new(db, event_bus, self.ledger_port())
    }

    pub fn reversal_event_inbox(
        &self,
        db: DatabaseConnection,
    ) -> MarketplaceReversalEventInboxService {
        MarketplaceReversalEventInboxService::new(db, self.financial_port())
    }

    pub fn provider_reversal_event_adapter(
        &self,
        db: DatabaseConnection,
    ) -> MarketplaceProviderReversalEventAdapter {
        MarketplaceProviderReversalEventAdapter::new(db, self.financial_port())
    }

    pub fn provider_reversal_backfill(
        &self,
        db: DatabaseConnection,
    ) -> MarketplaceProviderReversalBackfillService {
        MarketplaceProviderReversalBackfillService::new(db, self.financial_port())
    }

    pub fn payment_provider_event_observers(
        &self,
        db: DatabaseConnection,
    ) -> PaymentProviderEventObservers {
        PaymentProviderEventObservers::default()
            .with_observer(Arc::new(self.provider_reversal_event_adapter(db)))
    }

    pub fn operator_service(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> MarketplaceFinancialOperatorService {
        MarketplaceFinancialOperatorService::new(db, event_bus, self.ledger_port())
    }

    pub fn reversal_operator_service(
        &self,
        db: DatabaseConnection,
    ) -> MarketplaceReversalOperatorService {
        MarketplaceReversalOperatorService::new(db, self.financial_port())
    }
}
