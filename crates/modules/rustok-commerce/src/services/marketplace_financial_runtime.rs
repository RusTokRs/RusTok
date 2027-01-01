use std::sync::Arc;

use rustok_core::events::TransactionalEventBus;
use rustok_marketplace_allocation_ports::MarketplaceAllocationCommandPort;
use rustok_marketplace_balance_ports::{MarketplaceLedgerCommandPort, MarketplaceLedgerRuntime};
use rustok_marketplace_commission_ports::MarketplaceCommissionCommandPort;
use rustok_marketplace_ports::{
    MarketplaceFinancialCommandPort, MarketplaceFinancialProviderRuntime,
};
use rustok_order_ports::CheckoutOrderProjectionReadPort;
use rustok_payment_ports::{
    PaymentAdminReadPort, PaymentProviderEventObservers, PaymentProviderEventReadPort,
};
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
    order_projection: Option<Arc<dyn CheckoutOrderProjectionReadPort>>,
    payment_read: Option<Arc<dyn PaymentAdminReadPort>>,
    payment_event_read: Option<Arc<dyn PaymentProviderEventReadPort>>,
    ledger_port: Arc<dyn MarketplaceLedgerCommandPort>,
    ledger_runtime: Option<MarketplaceLedgerRuntime>,
    financial_provider: MarketplaceFinancialProviderRuntime,
    allocation_port: Option<Arc<dyn MarketplaceAllocationCommandPort>>,
    commission_port: Option<Arc<dyn MarketplaceCommissionCommandPort>>,
}

impl MarketplaceFinancialRuntime {
    pub fn new(
        ledger_port: Arc<dyn MarketplaceLedgerCommandPort>,
        financial_provider: MarketplaceFinancialProviderRuntime,
    ) -> Self {
        Self {
            order_projection: None,
            payment_read: None,
            payment_event_read: None,
            ledger_port,
            ledger_runtime: None,
            financial_provider,
            allocation_port: None,
            commission_port: None,
        }
    }

    pub fn with_financial_provider(
        mut self,
        financial_provider: MarketplaceFinancialProviderRuntime,
    ) -> Self {
        self.financial_provider = financial_provider;
        self
    }

    /// Compose the exact selected checkout and financial participants once.
    pub fn from_selected_ports(
        allocation: Arc<dyn MarketplaceAllocationCommandPort>,
        commission: Arc<dyn MarketplaceCommissionCommandPort>,
        ledger: Arc<dyn MarketplaceLedgerCommandPort>,
        financial_provider: MarketplaceFinancialProviderRuntime,
    ) -> Self {
        Self {
            order_projection: None,
            payment_read: None,
            payment_event_read: None,
            ledger_port: ledger,
            ledger_runtime: None,
            financial_provider,
            allocation_port: Some(allocation),
            commission_port: Some(commission),
        }
    }

    /// Preserve the selected Ledger pair for directories and Payout consumers.
    pub fn from_selected_ledger_runtime(
        allocation: Arc<dyn MarketplaceAllocationCommandPort>,
        commission: Arc<dyn MarketplaceCommissionCommandPort>,
        ledger: MarketplaceLedgerRuntime,
        financial_provider: MarketplaceFinancialProviderRuntime,
    ) -> Self {
        let mut runtime = Self::from_selected_ports(
            allocation,
            commission,
            ledger.command_port(),
            financial_provider,
        );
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
    pub fn in_process(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        let payment_read = rustok_payment::in_process_payment_admin_read_port(db.clone());
        let payment_event_read =
            rustok_payment::in_process_payment_provider_event_read_port(db.clone());
        let order_projection = rustok_order::in_process_checkout_order_projection_read_port(
            db.clone(),
            event_bus,
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        );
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
        let financial = rustok_marketplace::in_process_marketplace_financial_provider_runtime(
            commission.clone(),
            ledger.clone(),
        );
        Self::from_selected_ports(allocation.command_port(), commission, ledger, financial)
            .with_order_projection(Some(order_projection))
            .with_payment_read(Some(payment_read))
            .with_payment_event_read(Some(payment_event_read))
    }

    pub fn with_order_projection(
        mut self,
        projection: Option<Arc<dyn CheckoutOrderProjectionReadPort>>,
    ) -> Self {
        self.order_projection = projection;
        self
    }

    pub fn with_payment_read(
        mut self,
        payment_read: Option<Arc<dyn PaymentAdminReadPort>>,
    ) -> Self {
        self.payment_read = payment_read;
        self
    }

    pub fn selected_payment_read(&self) -> Option<Arc<dyn PaymentAdminReadPort>> {
        self.payment_read.clone()
    }

    pub fn with_payment_event_read(
        mut self,
        reader: Option<Arc<dyn PaymentProviderEventReadPort>>,
    ) -> Self {
        self.payment_event_read = reader;
        self
    }

    pub fn selected_payment_event_read(&self) -> Option<Arc<dyn PaymentProviderEventReadPort>> {
        self.payment_event_read.clone()
    }

    pub fn ledger_port(&self) -> Arc<dyn MarketplaceLedgerCommandPort> {
        self.ledger_port.clone()
    }

    pub fn financial_port(&self) -> Arc<dyn MarketplaceFinancialCommandPort> {
        self.financial_provider.command_port()
    }

    pub fn financial_provider_runtime(&self) -> MarketplaceFinancialProviderRuntime {
        self.financial_provider.clone()
    }

    pub fn paid_event_inbox(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> MarketplacePaidEventInboxService {
        MarketplacePaidEventInboxService::new(
            db,
            event_bus,
            self.ledger_port(),
            self.order_projection.clone(),
            self.payment_read.clone(),
        )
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
        MarketplaceProviderReversalEventAdapter::new(
            db,
            self.financial_port(),
            self.payment_read.clone(),
        )
    }

    pub fn provider_reversal_backfill(
        &self,
        db: DatabaseConnection,
    ) -> MarketplaceProviderReversalBackfillService {
        MarketplaceProviderReversalBackfillService::new(
            db,
            self.financial_port(),
            self.payment_read.clone(),
            self.payment_event_read.clone(),
        )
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
        MarketplaceFinancialOperatorService::new(
            db,
            event_bus,
            self.ledger_port(),
            self.order_projection.clone(),
            self.payment_read.clone(),
        )
    }

    pub fn reversal_operator_service(
        &self,
        db: DatabaseConnection,
    ) -> MarketplaceReversalOperatorService {
        MarketplaceReversalOperatorService::new(
            db,
            self.financial_port(),
            self.payment_read.clone(),
            self.payment_event_read.clone(),
        )
    }
}
