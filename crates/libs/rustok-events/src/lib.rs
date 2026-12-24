//! # RusToK Events
//!
//! Canonical event contracts and schemas library for the RusToK platform.
//!
//! `rustok-events` owns the shared event envelope definitions, root domain events,
//! bounded-family event contracts, and schema validation logic used across sovereign domain
//! modules and the host server.
//!
//! ## Architecture & Components
//!
//! - **Event Envelopes & Types**: [`EventEnvelope`] (and [`RootEventEnvelope`]) wrap root [`DomainEvent`]
//!   records carrying correlation, causation, tenant scope, and actor identity.
//! - **Bounded Typed Contracts**: [`ContractEventEnvelope`] and [`EventContract`] provide sealed,
//!   strongly-typed event payloads for high-throughput and cross-module workflows.
//! - **Schema Validation**: [`EventSchema`], [`FieldSchema`], [`ValidateEvent`], and [`event_schema`]
//!   enforce schema-driven fail-closed validation on serialization and deserialization.
//! - **Contract Digests**: [`event_contract_digests`] guarantees tamper-proof verification of all
//!   versioned event schemas against the committed release artifact.

mod auth_recovery_email;
mod blog_comments_schedule_audit;
mod brand_lifecycle;
mod checkout_operation;
mod contract;
mod forms_submission;
mod forum_mention;
mod forum_search_projection;
mod inventory_reservation;
mod inventory_source;
mod localized_index;
mod marketplace_listing;
mod marketplace_seller;
mod messenger;
mod persistent_consumer;
mod price_list_policy;
mod product_index_refresh;
mod rbac_artifact_permission;
mod rbac_role_mutation;
mod reactions;
mod sales_channel_index;
mod schema;
mod social_graph;
mod taxonomy_category_media;
mod translation_workflow;
mod types;
pub use persistent_consumer::{ConsumerEnableFlag, PersistentEventConsumerDeclaration};
pub mod validation;
mod workflow_signal;

pub use auth_recovery_email::{
    AUTH_RECOVERY_EMAIL_EVENT_SCHEMA, AUTH_RECOVERY_EMAIL_REQUESTED_EVENT_TYPE,
    AuthRecoveryEmailEvent,
};
pub use blog_comments_schedule_audit::{
    BLOG_COMMENTS_SCHEDULE_AUDIT_EVENT_SCHEMAS, BLOG_COMMENTS_SCHEDULE_AUDIT_EVENT_TYPE,
    BLOG_COMMENTS_SCHEDULE_AUDIT_SCHEMA_VERSION, BLOG_COMMENTS_SCHEDULE_AUDIT_STATE_KEY,
    BlogCommentsDelegationScheduleAuditEvent, blog_comments_schedule_audit_event_schema,
};
pub use brand_lifecycle::{
    BRAND_LIFECYCLE_EVENT_SCHEMAS, BrandLifecycleEvent, brand_lifecycle_event_schema,
};
pub use checkout_operation::{
    CHECKOUT_OPERATION_ADMISSION_CHANGED_EVENT_TYPE, CHECKOUT_OPERATION_ADMISSION_CLOSED,
    CHECKOUT_OPERATION_ADMISSION_OPEN, CHECKOUT_OPERATION_ADMISSION_SETTLING,
    CHECKOUT_OPERATION_ADMISSIONS, CHECKOUT_OPERATION_EVENT_SCHEMA_VERSION,
    CHECKOUT_OPERATION_EVENT_SCHEMAS, CHECKOUT_OPERATION_OUTCOME_COMPENSATED,
    CHECKOUT_OPERATION_OUTCOME_COMPENSATION_REQUIRED, CHECKOUT_OPERATION_OUTCOME_FAILED,
    CHECKOUT_OPERATION_OUTCOMES, CHECKOUT_OPERATION_PARK_REASON_ATTEMPTS_EXHAUSTED,
    CHECKOUT_OPERATION_PARK_REASON_MANUAL_RECONCILIATION, CHECKOUT_OPERATION_PARK_REASONS,
    CHECKOUT_OPERATION_PARKED_EVENT_TYPE, CHECKOUT_OPERATION_RECONCILED_EVENT_TYPE,
    CheckoutOperationEvent, checkout_operation_event_schema,
};
pub use contract::{
    ContractEventEnvelope, ContractEventPayload, EventContract, EventContractEnvelopeError,
};
pub use forms_submission::{
    FORMS_SUBMISSION_EVENT_SCHEMAS, FormSubmissionEvent, forms_submission_event_schema,
};
pub use forum_mention::{
    FORUM_MENTION_EVENT_SCHEMAS, ForumMentionEvent, forum_mention_event_schema,
};
pub use forum_search_projection::{
    FORUM_SEARCH_CONTRACT_CONSUMER_GROUP, FORUM_SEARCH_CONTRACT_TOPIC,
    FORUM_SEARCH_PROJECTION_EVENT_SCHEMAS, ForumSearchProjectionEvent,
    forum_search_projection_event_schema,
};
pub use inventory_reservation::{
    INVENTORY_RESERVATION_CHANGED_EVENT_TYPE, INVENTORY_RESERVATION_EVENT_SCHEMA_VERSION,
    INVENTORY_RESERVATION_EVENT_SCHEMAS, InventoryReservationEvent,
    inventory_reservation_event_schema,
};
pub use inventory_source::{
    INVENTORY_SOURCE_BASELINE_ACTIVATED_EVENT_TYPE, INVENTORY_SOURCE_CHANGED_EVENT_TYPE,
    INVENTORY_SOURCE_EVENT_SCHEMA_VERSION, INVENTORY_SOURCE_EVENT_SCHEMAS, InventorySourceEvent,
    inventory_source_event_schema,
};
pub use localized_index::{
    LOCALIZED_INDEX_EVENT_SCHEMAS, LOCALIZED_INDEX_REFRESH_EVENT_TYPE, LocalizedIndexRefreshEvent,
};
pub use marketplace_listing::{
    MARKETPLACE_LISTING_EVENT_SCHEMAS, MarketplaceListingEvent, marketplace_listing_event_schema,
};
pub use marketplace_seller::{
    MARKETPLACE_SELLER_EVENT_SCHEMAS, MarketplaceSellerEvent, marketplace_seller_event_schema,
};
pub use messenger::messenger_message_source_id;
pub use price_list_policy::{
    PRICE_LIST_POLICY_EVENT_SCHEMAS, PriceListPolicyEvent, price_list_policy_event_schema,
};
pub use product_index_refresh::{
    MAX_PRODUCT_INDEX_REFRESH_LOCALE_BYTES, PRODUCT_INDEX_LOCALE_REFRESH_REQUESTED_EVENT_TYPE,
    PRODUCT_INDEX_REFRESH_EVENT_SCHEMA_VERSION, PRODUCT_INDEX_REFRESH_EVENT_SCHEMAS,
    PRODUCT_INDEX_VARIANT_REFRESH_REQUESTED_EVENT_TYPE, ProductIndexRefreshEvent,
    product_index_refresh_event_schema,
};
pub use rbac_artifact_permission::{
    RBAC_ARTIFACT_PERMISSION_EVENT_SCHEMAS, RbacArtifactPermissionEvent,
    rbac_artifact_permission_event_schema,
};
pub use rbac_role_mutation::{
    RBAC_EVENT_USER_ROLE_ASSIGNMENT_REPAIRED, RBAC_EVENT_USER_ROLE_REPLACED,
    RBAC_ROLE_MUTATION_EVENT_SCHEMAS, RbacRoleMutationEvent, rbac_role_mutation_event_schema,
};
pub use reactions::{
    MAX_REACTIONS_EVENT_KEYS, REACTIONS_ACTOR_STATE_CHANGED_EVENT_TYPE,
    REACTIONS_EVENT_SCHEMA_VERSION, REACTIONS_EVENT_SCHEMAS,
    REACTIONS_SUBJECT_RECONCILED_EVENT_TYPE, ReactionsEvent, reactions_event_schema,
};
pub use sales_channel_index::{
    SALES_CHANNEL_INDEX_EVENT_SCHEMA, SALES_CHANNEL_INDEX_REFRESH_EVENT_TYPE,
    SalesChannelIndexRefreshEvent,
};
pub use schema::{
    EVENT_SCHEMAS, EventContractDigests, EventSchema, FieldSchema,
    contract_event_envelope_json_schema, contract_event_payload_json_schema,
    domain_event_json_schema, event_contract_digests, event_envelope_json_schema,
};
pub use social_graph::{
    SOCIAL_GRAPH_RELATION_EVENT_SCHEMAS, SocialGraphRelationEvent,
    social_graph_relation_event_schema,
};
pub use taxonomy_category_media::{
    TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_SCHEMA, TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_TYPE,
    TaxonomyCategoryMediaDetachedEvent,
};
pub use translation_workflow::{
    TRANSLATION_WORKFLOW_EVENT_SCHEMAS, TranslationWorkflowEvent, translation_workflow_event_schema,
};
pub use types::{DomainEvent, EventEnvelope, EventEnvelopeError};
pub use validation::{EventValidationError, ValidateEvent};
pub use workflow_signal::{
    MAX_WORKFLOW_SIGNAL_CHAIN, WORKFLOW_SIGNAL_EVENT_SCHEMA, WORKFLOW_SIGNAL_EVENT_TYPE,
    WorkflowSignalEvent,
};

pub use DomainEvent as RootDomainEvent;
pub use EventEnvelope as RootEventEnvelope;

pub fn event_schema(event_type: &str) -> Option<&'static EventSchema> {
    schema::event_schema(event_type)
        .or_else(|| {
            (event_type == TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_TYPE)
                .then_some(&TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_SCHEMA)
        })
        .or_else(|| {
            (event_type == AUTH_RECOVERY_EMAIL_REQUESTED_EVENT_TYPE)
                .then_some(&AUTH_RECOVERY_EMAIL_EVENT_SCHEMA)
        })
        .or_else(|| blog_comments_schedule_audit_event_schema(event_type))
        .or_else(|| checkout_operation_event_schema(event_type))
        .or_else(|| forum_mention_event_schema(event_type))
        .or_else(|| forum_search_projection_event_schema(event_type))
        .or_else(|| forms_submission_event_schema(event_type))
        .or_else(|| inventory_reservation_event_schema(event_type))
        .or_else(|| inventory_source_event_schema(event_type))
        .or_else(|| {
            LOCALIZED_INDEX_EVENT_SCHEMAS
                .iter()
                .find(|schema| schema.event_type == event_type)
        })
        .or_else(|| brand_lifecycle_event_schema(event_type))
        .or_else(|| price_list_policy_event_schema(event_type))
        .or_else(|| marketplace_listing_event_schema(event_type))
        .or_else(|| marketplace_seller_event_schema(event_type))
        .or_else(|| product_index_refresh_event_schema(event_type))
        .or_else(|| rbac_artifact_permission_event_schema(event_type))
        .or_else(|| rbac_role_mutation_event_schema(event_type))
        .or_else(|| reactions_event_schema(event_type))
        .or_else(|| {
            (event_type == SALES_CHANNEL_INDEX_REFRESH_EVENT_TYPE)
                .then_some(&SALES_CHANNEL_INDEX_EVENT_SCHEMA)
        })
        .or_else(|| social_graph_relation_event_schema(event_type))
        .or_else(|| translation_workflow_event_schema(event_type))
        .or_else(|| {
            (event_type == WORKFLOW_SIGNAL_EVENT_TYPE).then_some(&WORKFLOW_SIGNAL_EVENT_SCHEMA)
        })
}

pub fn event_schemas() -> impl Iterator<Item = &'static EventSchema> {
    EVENT_SCHEMAS
        .iter()
        .chain(BLOG_COMMENTS_SCHEDULE_AUDIT_EVENT_SCHEMAS.iter())
        .chain(BRAND_LIFECYCLE_EVENT_SCHEMAS.iter())
        .chain(PRICE_LIST_POLICY_EVENT_SCHEMAS.iter())
        .chain(CHECKOUT_OPERATION_EVENT_SCHEMAS.iter())
        .chain(FORUM_MENTION_EVENT_SCHEMAS.iter())
        .chain(FORUM_SEARCH_PROJECTION_EVENT_SCHEMAS.iter())
        .chain(FORMS_SUBMISSION_EVENT_SCHEMAS.iter())
        .chain(INVENTORY_RESERVATION_EVENT_SCHEMAS.iter())
        .chain(INVENTORY_SOURCE_EVENT_SCHEMAS.iter())
        .chain(LOCALIZED_INDEX_EVENT_SCHEMAS.iter())
        .chain(MARKETPLACE_LISTING_EVENT_SCHEMAS.iter())
        .chain(MARKETPLACE_SELLER_EVENT_SCHEMAS.iter())
        .chain(PRODUCT_INDEX_REFRESH_EVENT_SCHEMAS.iter())
        .chain(RBAC_ARTIFACT_PERMISSION_EVENT_SCHEMAS.iter())
        .chain(RBAC_ROLE_MUTATION_EVENT_SCHEMAS.iter())
        .chain(REACTIONS_EVENT_SCHEMAS.iter())
        .chain(std::iter::once(&SALES_CHANNEL_INDEX_EVENT_SCHEMA))
        .chain(SOCIAL_GRAPH_RELATION_EVENT_SCHEMAS.iter())
        .chain(TRANSLATION_WORKFLOW_EVENT_SCHEMAS.iter())
        .chain(std::iter::once(&WORKFLOW_SIGNAL_EVENT_SCHEMA))
        .chain(std::iter::once(&AUTH_RECOVERY_EMAIL_EVENT_SCHEMA))
        .chain(std::iter::once(
            &TAXONOMY_CATEGORY_MEDIA_DETACHED_EVENT_SCHEMA,
        ))
}

#[cfg(test)]
mod contract_tests;
