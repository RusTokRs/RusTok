use uuid::Uuid;

const MESSAGE_SOURCE_NAMESPACE: Uuid = Uuid::from_u128(0x5cdaba27_5bfe_4ec5_9ebb_9e26acc9ba9d);

/// Stable message source identity for consumers of `messenger.message.dispatched`.
/// The UUIDv5 name is the conversation UUID bytes followed by the big-endian message ID.
pub fn messenger_message_source_id(conversation_id: Uuid, message_id: u64) -> Uuid {
    let mut name = [0; 24];
    name[..16].copy_from_slice(conversation_id.as_bytes());
    name[16..].copy_from_slice(&message_id.to_be_bytes());
    Uuid::new_v5(&MESSAGE_SOURCE_NAMESPACE, &name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_source_identity_is_stable_and_scoped_to_the_message() {
        let conversation_id = Uuid::from_u128(0x018cc251_f400_75c7_93c2_5ff8877e1843);
        let first = messenger_message_source_id(conversation_id, 42);
        assert_ne!(first, messenger_message_source_id(conversation_id, 43));
        assert_ne!(first, messenger_message_source_id(Uuid::nil(), 42));
        assert_eq!(
            first,
            Uuid::from_u128(0xc4c923b2_7b1e_5c02_92db_c226793d33f3)
        );
    }
}
