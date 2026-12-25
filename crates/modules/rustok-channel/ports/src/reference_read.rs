use uuid::Uuid;

use crate::{ChannelIdentity, ChannelSelection};

/// The existing storage view of the caller, not a provider-selected database.
pub enum ChannelReferenceConnection<'a, C, T> {
    Connection(&'a C),
    Transaction(&'a T),
}

// Only the borrowed view is copied, not the backend connection or transaction.
impl<C, T> Copy for ChannelReferenceConnection<'_, C, T> {}
impl<C, T> Clone for ChannelReferenceConnection<'_, C, T> {
    fn clone(&self) -> Self {
        *self
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelReferenceReadError<E> {
    #[error("{0}")]
    InvalidReference(String),
    #[error("Channel reference storage failed")]
    Storage(#[source] E),
}

/// Resolves a persisted Channel reference for a trusted, authorized embedded
/// caller. Reuses the supplied connection or transaction and does not lock
/// the identity for writing. Inactive identities remain valid references.
/// This is not public channel admission. Missing, foreign and contradictory
/// references are errors, not unscoped reads.
#[async_trait::async_trait]
pub trait ChannelReferenceReadPort<C: Sync, T: Sync, E: Send>: Send + Sync {
    async fn read_channel_reference(
        &self,
        connection: ChannelReferenceConnection<'_, C, T>,
        tenant_id: Uuid,
        selector: ChannelSelection,
    ) -> Result<ChannelIdentity, ChannelReferenceReadError<E>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_reference_view_does_not_require_copy_backend_handles() {
        let connection = String::from("connection");
        let transaction = String::from("transaction");
        let view: ChannelReferenceConnection<'_, String, String> =
            ChannelReferenceConnection::Connection(&connection);
        let copied = view;
        assert!(
            matches!(view, ChannelReferenceConnection::Connection(value) if value == &connection)
        );
        assert!(
            matches!(copied, ChannelReferenceConnection::Connection(value) if value == &connection)
        );
        let view: ChannelReferenceConnection<'_, String, String> =
            ChannelReferenceConnection::Transaction(&transaction);
        assert!(
            matches!(view, ChannelReferenceConnection::Transaction(value) if value == &transaction)
        );
    }
}
