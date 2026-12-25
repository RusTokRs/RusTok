//! Deployment-selected Channel read and co-located native transaction capabilities.
//! The portable selection port is distinct from the native reference participants.

use rustok_channel_ports::{
    ActiveChannelSelectionPort, ChannelReferenceReadPort, ChannelWriteReferencePort,
};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct PricingChannelRuntime {
    reference_read: Option<
        Arc<
            dyn ChannelReferenceReadPort<
                    sea_orm::DatabaseConnection,
                    sea_orm::DatabaseTransaction,
                    sea_orm::DbErr,
                >,
        >,
    >,
    write_reference:
        Option<Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>>,
    active_selection: Option<Arc<dyn ActiveChannelSelectionPort>>,
}

impl PricingChannelRuntime {
    pub fn new(
        reference_read: Arc<
            dyn ChannelReferenceReadPort<
                    sea_orm::DatabaseConnection,
                    sea_orm::DatabaseTransaction,
                    sea_orm::DbErr,
                >,
        >,
        write_reference: Arc<
            dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>,
        >,
        active_selection: Arc<dyn ActiveChannelSelectionPort>,
    ) -> Self {
        Self {
            reference_read: Some(reference_read),
            write_reference: Some(write_reference),
            active_selection: Some(active_selection),
        }
    }
    pub fn with_active_selection(
        mut self,
        selection: Option<Arc<dyn ActiveChannelSelectionPort>>,
    ) -> Self {
        self.active_selection = selection;
        self
    }
    pub fn reference_read(
        &self,
    ) -> Option<
        Arc<
            dyn ChannelReferenceReadPort<
                    sea_orm::DatabaseConnection,
                    sea_orm::DatabaseTransaction,
                    sea_orm::DbErr,
                >,
        >,
    > {
        self.reference_read.clone()
    }
    pub fn write_reference(
        &self,
    ) -> Option<Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>>
    {
        self.write_reference.clone()
    }
    pub fn active_selection(&self) -> Option<Arc<dyn ActiveChannelSelectionPort>> {
        self.active_selection.clone()
    }
}

impl
    From<(
        Arc<
            dyn ChannelReferenceReadPort<
                    sea_orm::DatabaseConnection,
                    sea_orm::DatabaseTransaction,
                    sea_orm::DbErr,
                >,
        >,
        Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>,
        Arc<dyn ActiveChannelSelectionPort>,
    )> for PricingChannelRuntime
{
    fn from(
        (read, write, selection): (
            Arc<
                dyn ChannelReferenceReadPort<
                        sea_orm::DatabaseConnection,
                        sea_orm::DatabaseTransaction,
                        sea_orm::DbErr,
                    >,
            >,
            Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>,
            Arc<dyn ActiveChannelSelectionPort>,
        ),
    ) -> Self {
        Self::new(read, write, selection)
    }
}
