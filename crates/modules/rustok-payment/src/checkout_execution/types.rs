use super::*;

pub use rustok_payment_ports::{
    AuthorizeCheckoutPaymentCollectionRequest, CaptureCheckoutPaymentCollectionRequest,
    CheckoutPaymentExecutionPort, CheckoutPaymentIdentity, PrepareCheckoutPaymentCollectionRequest,
    ReadCheckoutPaymentCollectionRequest,
};

pub struct InProcessCheckoutPaymentExecutionPort {
    pub(crate) payment_service: PaymentService,
    pub(crate) operation_journal: PaymentProviderOperationJournal,
    pub(crate) provider_registry: PaymentProviderRegistry,
}
