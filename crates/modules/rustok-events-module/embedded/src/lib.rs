//! Events-owned native publisher and consumer composition contracts.
//! No installable module or host worker lifecycle is owned here.
#[cfg(any(feature = "outbox-publisher", feature = "iggy-publisher"))]
mod publisher;
#[cfg(any(feature = "outbox-publisher", feature = "iggy-publisher"))]
pub use publisher::{DatabaseEventWriter, database_publisher, database_transport};
mod retry_settings;
pub use retry_settings::{DlqSettings, RelayRetryPolicy};
#[cfg(feature = "iggy-consumer")]
mod consumer_retry;
#[cfg(feature = "iggy-consumer")]
pub use consumer_retry::{ConsumerRetryPolicy, DEFAULT_CONSUMER_IDLE_POLL_MS, consumer_idle_poll};
#[cfg(feature = "iggy-consumer")]
mod contract_consumer;
#[cfg(feature = "iggy-consumer")]
pub use contract_consumer::{
    ContractConsumer, ContractDecodeFailure, ContractDelivery, ContractEventDelivery,
    ContractPoison, NeutralPoisonError, NeutralPoisonPolicy, establish_neutral_poison_result,
    lookup_neutral_poison_receipt,
};
#[cfg(feature = "iggy-consumer")]
mod cursor_admission;
#[cfg(feature = "iggy-consumer")]
pub use cursor_admission::{
    ConsumerLoopExit, ConsumerOpenError, finish_iggy_consumer, open_admitted_contract_consumer,
    open_iggy_consumer, receive_delivery_until_stop,
};
#[cfg(feature = "iggy-consumer")]
pub use rustok_iggy_connector::migrations::{
    ConsumerPoisonClaimGuard, ConsumerPoisonIdentity, ConsumerPoisonReceipt,
    ConsumerPoisonReceiptError, ConsumerPoisonReceiptInspector, ConsumerPoisonReceiptState,
    ConsumerPoisonReceiptStore, ConsumerPoisonReceiptSummary, fence_owner_poison_claim,
};

mod profile;
pub use profile::EventDeliveryProfile;
#[cfg(feature = "profile-read")]
pub mod event_delivery_settings;
#[cfg(feature = "profile-read")]
mod profile_read;
#[cfg(feature = "profile-read")]
pub use profile_read::{EventDeliverySettingsError, SINGLETON_ID, desired_profile};
#[cfg(feature = "iggy-consumer")]
mod offline;
#[cfg(feature = "iggy-consumer")]
pub use offline::verify_offline_source_settlement_on;
#[cfg(all(feature = "iggy-consumer", feature = "profile-read"))]
pub use offline::{
    OfflineContractDrainObserver, OfflineOwnerRouteSettlement, OfflineSubscriptionSettlement,
};
#[cfg(all(feature = "iggy-consumer", feature = "profile-read"))]
pub use rustok_iggy::{
    IggyConfig as OfflineIggyConfig, IggyCutoverBoundary as OfflineContractBoundary,
};
