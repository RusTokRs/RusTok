//! Native distribution compatibility for historically registered Notifications
//! intake claims. It is independent of producer runtime membership and does
//! not grant any audience, tenant, or delivery authorization. New native
//! owner declarations must use a separately admitted decoder contract, not
//! extend this frozen compatibility list or the executable host.

use std::sync::Arc;

use rustok_events::{
    ContractEventEnvelope, ContractEventPayload, DomainEvent, EventEnvelope, ForumMentionEvent,
    messenger_message_source_id,
};
use rustok_notifications::api::{
    NotificationSourceEventRef, NotificationSourceSlug, NotificationTypeKey,
};
use rustok_notifications::{
    NotificationError, NotificationIntakeSource, NotificationOutboxEnvelopeDecoder,
    NotificationOutboxEnvelopeRecord, NotificationResult,
};
use uuid::Uuid;

/// Host-facing canonical intake boundary, extending the Notifications-owned
/// SQL decoder port. Executable hosts never select or inspect a producer
/// decoder implementation.
pub trait CanonicalNotificationIntakeDecoder: NotificationOutboxEnvelopeDecoder {
    fn accepts_event_type(&self, event_type: &str) -> bool;
    fn decode_contract(
        &self,
        envelope: &ContractEventEnvelope,
    ) -> NotificationResult<NotificationIntakeSource>;
}

/// The distribution supplies the same immutable historical decoder to both
/// the SQL intake worker and the acknowledged Iggy transport adapter.
pub fn notification_intake_decoder() -> Arc<dyn CanonicalNotificationIntakeDecoder> {
    Arc::new(LegacyNotificationEnvelopeDecoder)
}

const FORUM_SOURCE: &str = "forum";
const FORUM_TOPIC_CREATED: &str = "forum.topic.created";
const FORUM_TOPIC_REPLIED: &str = "forum.topic.replied";
const FORUM_USER_MENTION_ADDED: &str = "forum.mention.user_added";
const MESSENGER_SOURCE: &str = "messenger";
const MESSENGER_MESSAGE_DISPATCHED: &str = "messenger.message.dispatched";
const HISTORICAL_NOTIFICATION_EVENT_TYPES: [&str; 4] = [
    FORUM_TOPIC_CREATED,
    FORUM_TOPIC_REPLIED,
    FORUM_USER_MENTION_ADDED,
    MESSENGER_MESSAGE_DISPATCHED,
];
#[derive(Debug, Default)]
struct LegacyNotificationEnvelopeDecoder;

impl NotificationOutboxEnvelopeDecoder for LegacyNotificationEnvelopeDecoder {
    fn decode(
        &self,
        record: &NotificationOutboxEnvelopeRecord,
    ) -> NotificationResult<NotificationSourceEventRef> {
        self.decode_source(record)
            .map(NotificationIntakeSource::into_current)
    }

    fn decode_source(
        &self,
        record: &NotificationOutboxEnvelopeRecord,
    ) -> NotificationResult<NotificationIntakeSource> {
        let envelope = match serde_json::from_value::<ContractEventEnvelope>(record.payload.clone())
        {
            Ok(envelope) => envelope,
            Err(_) => {
                let root = serde_json::from_value::<EventEnvelope>(record.payload.clone())?;
                ContractEventEnvelope::from_root_envelope(root)
                    .map_err(|_| NotificationError::InvalidEvent)?
            }
        };
        if envelope.id() != record.outbox_event_id
            || envelope.event_type() != record.event_type
            || i16::try_from(envelope.schema_version()).ok() != Some(record.schema_version)
        {
            return Err(NotificationError::InvalidEvent);
        }
        self.decode_contract(&envelope)
    }

    fn accepted_event_types(&self) -> Vec<String> {
        HISTORICAL_NOTIFICATION_EVENT_TYPES
            .map(str::to_string)
            .to_vec()
    }
}

impl CanonicalNotificationIntakeDecoder for LegacyNotificationEnvelopeDecoder {
    /// The historical obligations must remain claimed even when the native
    /// Forum or Messenger runtime is absent from the selected deployment.
    fn accepts_event_type(&self, event_type: &str) -> bool {
        HISTORICAL_NOTIFICATION_EVENT_TYPES.contains(&event_type)
    }

    /// Decode the canonical envelope used by both durable transports.
    fn decode_contract(
        &self,
        envelope: &ContractEventEnvelope,
    ) -> NotificationResult<NotificationIntakeSource> {
        let tenant_id = envelope.tenant_id();
        let event_id = envelope.id();
        match envelope
            .payload()
            .map_err(|_| NotificationError::InvalidEvent)?
        {
            ContractEventPayload::Root(DomainEvent::ForumTopicCreated { topic_id, .. }) => {
                source_event_ref(tenant_id, *topic_id, FORUM_SOURCE, FORUM_TOPIC_CREATED, 1)
            }
            // One fan-out per reply. The provider resolves its topic and audience.
            ContractEventPayload::Root(DomainEvent::ForumTopicReplied { reply_id, .. }) => {
                source_event_ref(tenant_id, *reply_id, FORUM_SOURCE, FORUM_TOPIC_REPLIED, 1)
            }
            ContractEventPayload::ForumMention(ForumMentionEvent::UserMentionAdded {
                source_revision_id,
                ..
            }) => source_event_ref(
                tenant_id,
                event_id,
                FORUM_SOURCE,
                FORUM_USER_MENTION_ADDED,
                u64::try_from(*source_revision_id).map_err(|_| NotificationError::InvalidEvent)?,
            ),
            ContractEventPayload::Root(DomainEvent::MessengerMessageDispatched {
                conversation_id,
                message_id,
                ..
            }) => {
                let revision =
                    u64::try_from(*message_id).map_err(|_| NotificationError::InvalidEvent)?;
                source_event_ref(
                    tenant_id,
                    messenger_message_source_id(*conversation_id, revision),
                    MESSENGER_SOURCE,
                    MESSENGER_MESSAGE_DISPATCHED,
                    revision,
                )?
                .with_previous_id(*conversation_id)
            }
            _ => Err(NotificationError::InvalidEvent),
        }
    }
}

fn source_event_ref(
    tenant_id: Uuid,
    event_id: Uuid,
    source_slug: &str,
    event_type: &str,
    source_revision: u64,
) -> NotificationResult<NotificationIntakeSource> {
    NotificationSourceEventRef::new(
        tenant_id,
        event_id,
        NotificationSourceSlug::new(source_slug).map_err(|_| NotificationError::InvalidEvent)?,
        NotificationTypeKey::new(event_type).map_err(|_| NotificationError::InvalidEvent)?,
        source_revision,
    )
    .map(Into::into)
    .map_err(|_| NotificationError::InvalidEvent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_maps_root_topic_and_contract_mention_semantics() {
        let tenant_id = Uuid::new_v4();
        let topic_id = Uuid::new_v4();
        let topic = EventEnvelope::new(
            tenant_id,
            Some(Uuid::new_v4()),
            DomainEvent::ForumTopicCreated {
                topic_id,
                category_id: Uuid::new_v4(),
                author_id: Some(Uuid::new_v4()),
                locale: "en".to_string(),
            },
        );
        let topic_record = NotificationOutboxEnvelopeRecord {
            outbox_event_id: topic.id,
            event_type: topic.event_type.clone(),
            schema_version: i16::try_from(topic.schema_version).expect("schema fits"),
            payload: serde_json::to_value(topic).expect("topic envelope serializes"),
        };
        let decoded = LegacyNotificationEnvelopeDecoder
            .decode(&topic_record)
            .expect("topic envelope decodes");
        assert_eq!(decoded.tenant_id(), tenant_id);
        assert_eq!(decoded.event_id(), topic_id);
        assert_eq!(decoded.event_type().as_str(), FORUM_TOPIC_CREATED);
        assert_eq!(decoded.source_revision(), 1);
        assert_eq!(decoded.source().as_str(), FORUM_SOURCE);
        let mismatched_schema = NotificationOutboxEnvelopeRecord {
            schema_version: topic_record.schema_version.checked_add(1).unwrap(),
            ..topic_record
        };
        assert!(matches!(
            LegacyNotificationEnvelopeDecoder.decode(&mismatched_schema),
            Err(NotificationError::InvalidEvent)
        ));

        let reply_topic_id = Uuid::new_v4();
        let reply_id = Uuid::new_v4();
        let reply = EventEnvelope::new(
            tenant_id,
            Some(Uuid::new_v4()),
            DomainEvent::ForumTopicReplied {
                topic_id: reply_topic_id,
                reply_id,
                author_id: Some(Uuid::new_v4()),
            },
        );
        let reply_record = NotificationOutboxEnvelopeRecord {
            outbox_event_id: reply.id,
            event_type: reply.event_type.clone(),
            schema_version: i16::try_from(reply.schema_version).expect("schema fits"),
            payload: serde_json::to_value(reply).expect("reply envelope serializes"),
        };
        let decoded_reply = LegacyNotificationEnvelopeDecoder
            .decode(&reply_record)
            .expect("reply envelope decodes");
        assert_eq!(decoded_reply.tenant_id(), tenant_id);
        assert_eq!(decoded_reply.event_id(), reply_id);
        assert_eq!(decoded_reply.event_type().as_str(), FORUM_TOPIC_REPLIED);
        assert_eq!(decoded_reply.source_revision(), 1);
        assert_eq!(decoded_reply.source().as_str(), FORUM_SOURCE);

        let mismatched = NotificationOutboxEnvelopeRecord {
            outbox_event_id: reply_record.outbox_event_id,
            event_type: FORUM_TOPIC_CREATED.to_string(),
            schema_version: reply_record.schema_version,
            payload: reply_record.payload.clone(),
        };
        assert!(
            LegacyNotificationEnvelopeDecoder
                .decode(&mismatched)
                .is_err(),
            "a replied payload under another event type must not be claimed as a topic"
        );

        let mention_revision = 7_i64;
        let mention = ContractEventEnvelope::new(
            tenant_id,
            Some(Uuid::new_v4()),
            ForumMentionEvent::UserMentionAdded {
                source_kind: "topic".to_string(),
                source_id: topic_id,
                source_revision_id: mention_revision,
                source_locale: "en".to_string(),
                mentioned_user_id: Uuid::new_v4(),
            },
        )
        .expect("mention envelope validates");
        let mention_id = mention.id();
        let mention_record = NotificationOutboxEnvelopeRecord {
            outbox_event_id: mention_id,
            event_type: mention.event_type().to_string(),
            schema_version: i16::try_from(mention.schema_version()).expect("schema fits"),
            payload: serde_json::to_value(mention).expect("mention envelope serializes"),
        };
        let decoded = LegacyNotificationEnvelopeDecoder
            .decode(&mention_record)
            .expect("mention envelope decodes");
        assert_eq!(decoded.event_id(), mention_id);
        assert_eq!(decoded.event_type().as_str(), FORUM_USER_MENTION_ADDED);
        assert_eq!(decoded.source_revision(), mention_revision as u64);
        assert_eq!(decoded.tenant_id(), tenant_id);
        assert_eq!(decoded.source().as_str(), FORUM_SOURCE);
    }

    #[test]
    fn intake_claims_exactly_the_decoded_event_types() {
        assert_eq!(
            LegacyNotificationEnvelopeDecoder.accepted_event_types(),
            vec![
                FORUM_TOPIC_CREATED.to_string(),
                FORUM_TOPIC_REPLIED.to_string(),
                FORUM_USER_MENTION_ADDED.to_string(),
                MESSENGER_MESSAGE_DISPATCHED.to_string(),
            ]
        );
        for event_type in LegacyNotificationEnvelopeDecoder.accepted_event_types() {
            assert!(LegacyNotificationEnvelopeDecoder.accepts_event_type(&event_type));
        }
        assert!(!LegacyNotificationEnvelopeDecoder.accepts_event_type("tenant.created"));
        assert!(!LegacyNotificationEnvelopeDecoder.accepts_event_type("forum.topic.updated"));
        assert!(!LegacyNotificationEnvelopeDecoder.accepts_event_type(""));

        let tenant_id = Uuid::new_v4();
        let foreign = ContractEventEnvelope::from_root_envelope(EventEnvelope::new(
            tenant_id,
            None,
            DomainEvent::TenantCreated { tenant_id },
        ))
        .unwrap();
        assert!(!LegacyNotificationEnvelopeDecoder.accepts_event_type(foreign.event_type()));
        assert!(matches!(
            LegacyNotificationEnvelopeDecoder.decode_contract(&foreign),
            Err(NotificationError::InvalidEvent)
        ));
    }

    #[test]
    fn decoder_claims_and_decodes_messenger_message_dispatched() {
        let tenant_id = Uuid::new_v4();
        let conversation_id = Uuid::new_v4();
        let sender_id = Uuid::new_v4();
        let message_id = 42_i64;

        let msg_event = EventEnvelope::new(
            tenant_id,
            Some(sender_id),
            DomainEvent::MessengerMessageDispatched {
                conversation_id,
                message_id,
                sender_id,
            },
        );

        let record = NotificationOutboxEnvelopeRecord {
            outbox_event_id: msg_event.id,
            event_type: msg_event.event_type.clone(),
            schema_version: i16::try_from(msg_event.schema_version).expect("schema fits"),
            payload: serde_json::to_value(&msg_event).expect("payload serializes"),
        };

        let decoded = LegacyNotificationEnvelopeDecoder
            .decode(&record)
            .expect("messenger envelope decodes");
        assert_eq!(decoded.tenant_id(), tenant_id);
        assert_eq!(
            decoded.event_id(),
            messenger_message_source_id(conversation_id, 42)
        );
        assert_eq!(decoded.source().as_str(), MESSENGER_SOURCE);
        assert_eq!(decoded.event_type().as_str(), MESSENGER_MESSAGE_DISPATCHED);
        assert_eq!(decoded.source_revision(), 42);

        let broker_envelope = ContractEventEnvelope::from_root_envelope(msg_event).unwrap();
        let sealed = NotificationOutboxEnvelopeRecord {
            payload: serde_json::to_value(broker_envelope.clone()).unwrap(),
            ..record
        };
        let sealed_event = LegacyNotificationEnvelopeDecoder.decode(&sealed).unwrap();
        assert_eq!(sealed_event, decoded);
        let expected = NotificationIntakeSource::from(decoded)
            .with_previous_id(conversation_id)
            .unwrap();
        assert_eq!(
            LegacyNotificationEnvelopeDecoder
                .decode_contract(&broker_envelope)
                .unwrap(),
            expected
        );
        assert_eq!(
            LegacyNotificationEnvelopeDecoder
                .decode_source(&sealed)
                .unwrap(),
            expected
        );
        let next = ContractEventEnvelope::from_root_envelope(EventEnvelope::new(
            tenant_id,
            Some(sender_id),
            DomainEvent::MessengerMessageDispatched {
                conversation_id,
                message_id: message_id + 1,
                sender_id,
            },
        ))
        .unwrap();
        let next_source = LegacyNotificationEnvelopeDecoder
            .decode_contract(&next)
            .unwrap()
            .into_current();
        assert_eq!(
            next_source.event_id(),
            messenger_message_source_id(conversation_id, 43)
        );

        let mismatched_id = NotificationOutboxEnvelopeRecord {
            outbox_event_id: Uuid::new_v4(),
            ..sealed
        };
        assert!(matches!(
            LegacyNotificationEnvelopeDecoder.decode(&mismatched_id),
            Err(NotificationError::InvalidEvent)
        ));
    }
}
