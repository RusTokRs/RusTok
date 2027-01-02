//! # RusToK Forum
//!
//! Forum domain module for the RusToK platform.
//!
//! Provides categories, topics, replies, moderation workflows, user trust tiers,
//! audience policies, and rich-text discussion state.

#[cfg(feature = "server")]
pub mod attachment_relation;
#[cfg(feature = "server")]
pub mod audience;
#[cfg(feature = "server")]
pub mod category_images;
#[cfg(feature = "server")]
pub mod category_read_transport;
#[cfg(feature = "server")]
mod channel_availability;
#[cfg(feature = "server")]
pub use channel_availability::ForumChannelAvailability;
#[cfg(feature = "server")]
pub mod constants;
#[cfg(feature = "server")]
pub mod controllers;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
pub mod export_mapping;
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "server")]
pub mod import_inspection;
#[cfg(feature = "server")]
pub mod import_mapping;
#[cfg(feature = "server")]
pub mod import_relation_preparation;
#[cfg(feature = "server")]
pub mod import_resolution;
#[cfg(feature = "server")]
pub mod import_tombstone_preparation;
#[cfg(feature = "server")]
pub mod import_write_preparation;
#[cfg(feature = "server")]
pub mod mentions;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod moderation_report;
#[cfg(feature = "server")]
mod moderation_subject;
#[cfg(feature = "server")]
mod moderation_transport;
#[cfg(feature = "server")]
pub use moderation_transport::native_moderation_audience_port_context;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod notification_recipient;
#[cfg(feature = "server")]
mod notification_source;
#[cfg(feature = "server")]
pub mod openapi;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod publication_locale;
#[cfg(feature = "server")]
mod reaction_subject;
#[cfg(feature = "server")]
pub mod reply_create_transport;
#[cfg(feature = "server")]
pub mod reply_read_transport;
#[cfg(feature = "server")]
pub mod richtext;
#[cfg(feature = "server")]
mod search_projection;
#[cfg(feature = "server")]
mod search_projection_author;
#[cfg(feature = "server")]
mod seo_audience_targets;
#[cfg(feature = "server")]
mod seo_targets;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
pub mod state_machine;
#[cfg(feature = "server")]
pub mod subscription;
#[cfg(feature = "server")]
pub mod topic_covers;
#[cfg(feature = "server")]
pub mod topic_create_transport;
#[cfg(feature = "server")]
pub mod topic_read_transport;
#[cfg(feature = "server")]
pub use publication_locale::ForumPublicationLocale;
#[cfg(feature = "server")]
pub mod visibility;

#[cfg(feature = "server")]
pub use attachment_relation::{
    ForumAttachmentRelationAdmissionError, ForumAttachmentRelationAdmissionRequest,
    ForumAttachmentRelationInput, ForumAttachmentRelationPreparer, ForumAttachmentRelationRecord,
    ForumAttachmentRelationRevision, ForumAttachmentRelationRevisionError,
    ForumAttachmentRelationSet, ForumAttachmentRelationWriteKind, ForumAttachmentSourceRevision,
    ForumAttachmentUsage, ForumPreparedAttachmentRelation, ForumPreparedAttachmentRelationBatch,
    MAX_FORUM_ATTACHMENT_CAPTION_BYTES, MAX_FORUM_ATTACHMENTS_PER_SET,
};
#[cfg(feature = "server")]
pub use audience::{
    FORUM_AUDIENCE_FACTS_CAPABILITY, FORUM_AUDIENCE_FACTS_CAPABILITY_UNAVAILABLE,
    ForumAudienceConstraints, ForumAudienceDecision, ForumAudienceDecisionReason,
    ForumAudienceEvaluator, ForumAudienceFacts, ForumAudienceFactsPort, ForumAudienceFactsRequest,
    ForumAudienceFactsResolver, MAX_FORUM_AUDIENCE_CHANNELS, MAX_FORUM_AUDIENCE_EXPLICIT_USERS,
    MAX_FORUM_AUDIENCE_GROUPS, MAX_FORUM_AUDIENCE_ROLES, MAX_FORUM_AUDIENCE_TRUST_LEVEL,
    SharedForumAudienceFactsPort,
};
#[cfg(feature = "server")]
pub use category_read_transport::{
    ForumCategoryReadOperation, ForumCategoryReadTransport, category_read_audience_port_context,
};
#[cfg(feature = "server")]
pub use constants::{
    FORUM_MODULE_SLUG, KIND_CATEGORY, KIND_REPLY, KIND_TOPIC, reply_status, topic_status,
};
#[cfg(feature = "server")]
pub use dto::{
    CategoryBreadcrumb, CategoryCursorPage, CategoryCursorQuery, CategoryListItem,
    CategoryPlacementResponse, CategoryReadModel, CategoryResponse,
    CategorySubtreeLifecycleResponse, CategoryTopicPolicyResponse, CategoryTreeNode,
    CategoryTreeQuery, CategoryTreeResponse, CreateCategoryInput, CreateReplyCommandInput,
    CreateReplyInput, CreateTopicCommandInput, CreateTopicInput, DEFAULT_FORUM_READ_LIMIT,
    ForumDomainEventQuery, ForumDomainEventResponse, ForumModuleSettings,
    ForumProjectionOwnerHeadResponse, ForumProjectionOwnerRevisionImpact,
    ForumProjectionOwnerRevisionResponse, ForumQuoteContentQuery, ForumQuoteContentResponse,
    ForumQuoteReferenceInput, ForumQuoteTargetKindInput, ForumRelationQuoteResponse,
    ForumRelationSnapshotQuery, ForumRelationSnapshotResponse, ForumReplyStreamWidgetPreview,
    ForumSavedQuoteReference, ForumSettingsValidationError, ForumSubscriptionPolicyResponse,
    ForumSubscriptionResponse, ForumSubscriptionTargetType, ForumTopicDetailWidgetPreview,
    ForumTopicListOrder, ForumTopicListWidgetPreview, ForumUserStatsResponse,
    ForumWidgetCapabilityRequirements, ForumWidgetCatalogItem, ForumWidgetCatalogResponse,
    ForumWidgetCompatibilityEntry, ForumWidgetErrorMapping, ForumWidgetPreviewPayload,
    ForumWidgetPreviewResponse, ForumWidgetPropsValidationResponse, ForumWidgetValidationIssue,
    ListRepliesFilter, ListTopicsFilter, MAX_FORUM_CATEGORY_TREE_DEPTH,
    MAX_FORUM_CATEGORY_TREE_NODES, MAX_FORUM_READ_LIMIT, MoveCategoryInput, MoveCategoryResponse,
    PreviewForumWidgetInput, ReorderCategorySiblingsInput, ReorderCategorySiblingsResponse,
    ReplyCursor, ReplyCursorPage, ReplyCursorQuery, ReplyListItem, ReplyListItemPage, ReplyPage,
    ReplyReadModel, ReplyResponse, ReplyRevisionResponse, SetForumQuotesInput, TopicCursorPage,
    TopicCursorQuery, TopicListCursor, TopicListItem, TopicListItemPage, TopicPage, TopicReadModel,
    TopicResponse, TopicRevisionResponse, TopicUnreadCursorPage, TopicUnreadCursorQuery,
    TopicUnreadReadModel, TopicUnreadSummaryReadModel, UpdateCategoryInput,
    UpdateCategoryTopicPolicyInput, UpdateForumSubscriptionInput,
    UpdateForumSubscriptionPolicyInput, UpdateReplyCommandInput, UpdateReplyInput,
    UpdateTopicCommandInput, UpdateTopicInput, ValidateForumWidgetPropsInput,
    bounded_forum_read_limit, deserialize_forum_read_limit,
};
#[cfg(feature = "server")]
pub use entities::*;
#[cfg(feature = "server")]
pub use entities::{
    ForumAttachmentRelation, ForumAttachmentRelationHead, ForumCategory,
    ForumCategoryAudiencePolicyEntity, ForumCategoryLifecycle,
    ForumCategoryModerationAudiencePolicyEntity, ForumCategoryPolicy,
    ForumCategoryReplyCreateAudiencePolicyEntity, ForumCategoryTopicCreateAudiencePolicyEntity,
    ForumDomainEvent, ForumRelationRevision, ForumReply, ForumReplyRevision, ForumTopic,
    ForumTopicAudiencePolicyEntity, ForumTopicMergeAudienceOutcome,
    ForumTopicMergeAudienceReconciliationEntity, ForumTopicMergeOperationEntity,
    ForumTopicMergeReadStateReconciliationEntity, ForumTopicMergeSolutionResolutionEntity,
    ForumTopicMergeSubscriptionReconciliationEntity, ForumTopicMergeTagReconciliationEntity,
    ForumTopicMergeVoteReconciliationEntity, ForumTopicReadStateEntity,
    ForumTopicReplyCreateAudiencePolicyEntity, ForumTopicRevision, ForumUserTrustChangeKind,
    ForumUserTrustRevisionEntity, ForumUserTrustStateEntity,
};
#[cfg(feature = "server")]
pub use entities::{
    forum_category, forum_reply, forum_reply_body, forum_topic, forum_topic_tag,
    forum_topic_translation,
};
#[cfg(feature = "server")]
pub use error::{ForumError, ForumResult};
#[cfg(feature = "server")]
pub use export_mapping::{
    FORUM_EXPORT_SCHEMA_V1, ForumExportCategoryRecord, ForumExportFragment,
    ForumExportMappingError, ForumExportOwnerViewBatch, ForumExportReplyRecord,
    ForumExportTopicRecord, ForumExportUserRef, ForumOwnerExportMapper,
    MAX_FORUM_EXPORT_OWNER_VIEWS_PER_FRAGMENT,
};
#[cfg(feature = "server")]
pub use graphql::{ForumMutation, ForumQuery};
#[cfg(feature = "server")]
pub use import_inspection::{
    ForumImportDependencyDisposition, ForumImportDependencyIssue, ForumImportDependencyRelation,
    MAX_FORUM_IMPORT_DEPENDENCY_ISSUES_PER_BATCH, NodebbForumImportInspection,
    NodebbForumImportInspector,
};
#[cfg(feature = "server")]
pub use import_mapping::{
    FORUM_IMPORT_SOURCE_NODEBB, ForumImportCandidateBatch, ForumImportCategoryCandidate,
    ForumImportEntityKind, ForumImportExternalRef, ForumImportMappingError,
    ForumImportPostCandidate, ForumImportPostRole, ForumImportTopicCandidate,
    MAX_FORUM_IMPORT_SOURCE_RECORDS_PER_BATCH, NodebbCategoryRecord, NodebbExportBatch,
    NodebbForumImportMapper, NodebbPostRecord, NodebbTopicRecord,
};
#[cfg(feature = "server")]
pub use import_relation_preparation::{
    ForumImportContentRelationDecision, ForumImportMentionBinding, ForumImportRelationEventMode,
    ForumImportRelationMode, ForumImportRelationPreparationError,
    ForumImportRelationPreparationRequest, ForumImportRelationPreparer,
    ForumPreparedImportContentRelations, ForumPreparedImportMention,
    ForumPreparedImportRelationBatch, MAX_FORUM_IMPORT_RELATION_TARGETS_PER_BATCH,
};
#[cfg(feature = "server")]
pub use import_resolution::{
    ForumImportApplicationResolutionRequest, ForumImportApplicationResolver,
    ForumImportIdentityBinding, ForumImportResolutionError, ForumImportTargetIdentityKind,
    ForumResolvedImportApplicationBatch, ForumResolvedImportAuthor, ForumResolvedImportCategory,
    ForumResolvedImportReply, ForumResolvedImportTopic,
    MAX_FORUM_IMPORT_RESOLUTION_BINDINGS_PER_BATCH,
};
#[cfg(feature = "server")]
pub use import_tombstone_preparation::{
    ForumImportReplyTombstoneFact, ForumImportTombstonePreparationError,
    ForumImportTombstonePreparationRequest, ForumImportTombstonePreparer,
    ForumPreparedDeletedReplyTombstone, ForumPreparedImportTombstoneBatch,
    MAX_FORUM_IMPORT_REPLY_TOMBSTONES_PER_BATCH, NodebbForumReplyTombstoneMapper,
    NodebbReplyTombstoneRecord,
};
#[cfg(feature = "server")]
pub use import_write_preparation::{
    ForumImportCategoryWriteDecision, ForumImportReplyWriteDecision, ForumImportTopicWriteDecision,
    ForumImportWriteEventMode, ForumImportWritePreparationError,
    ForumImportWritePreparationRequest, ForumImportWritePreparer, ForumPreparedImportCategory,
    ForumPreparedImportReply, ForumPreparedImportTopic, ForumPreparedImportWriteBatch,
    MAX_FORUM_IMPORT_WRITE_RECORDS_PER_BATCH,
};
#[cfg(feature = "server")]
pub use mentions::{
    FORUM_MAX_MENTION_TARGETS_PER_REVISION, FORUM_MAX_QUOTE_REFERENCES_PER_REVISION,
    FORUM_MENTION_PROFILES_CAPABILITY, ForumContentTarget, ForumContentTargetKind,
    ForumMentionAudience, ForumMentionCandidates, ForumMentionDiff, ForumMentionEventCandidate,
    ForumMentionEventTarget, ForumMentionPolicy, ForumMentionRevisionProjection,
    ForumMentionTransactionReader, ForumQuoteReference, ForumResolvedMentions,
    ForumRevisionIdentity, ResolvedForumMention, SharedForumMentionReader, diff_forum_mentions,
    extract_forum_mention_candidates, resolve_forum_mentions, validate_forum_quote_references,
};
#[cfg(feature = "server")]
pub use moderation_report::{
    FORUM_MODERATION_REPORT_CAPABILITY, ForumModerationReportCommand, ForumModerationReportPort,
    SharedForumModerationReportPort,
};
#[cfg(feature = "server")]
pub use moderation_subject::{FORUM_MODERATION_MODULE, ForumModerationSubjectAdapterFactory};
#[cfg(feature = "server")]
pub use module::ForumModule;
#[cfg(feature = "server")]
pub use notification_recipient::{
    FORUM_NOTIFICATION_RECIPIENT_CONTEXT_CAPABILITY,
    FORUM_NOTIFICATION_RECIPIENT_CONTEXT_CAPABILITY_UNAVAILABLE, ForumNotificationRecipientContext,
    ForumNotificationRecipientContextPort, ForumNotificationRecipientContextRequest,
    ForumNotificationRecipientContextResolver, SharedForumNotificationRecipientContextPort,
};
#[cfg(feature = "server")]
pub use ports::{
    AsForumTaxonomyConnection, ForumTaxonomyCategoryLocaleCopy, ForumTaxonomyCategorySnapshot,
    ForumTaxonomyConnection, ForumTaxonomyPlacement, ForumTaxonomyPort, ForumTaxonomyRouteMatch,
    ForumTaxonomySyncCategoryInput, NoopForumTaxonomyPort,
};
#[cfg(feature = "server")]
pub use reaction_subject::{
    FORUM_REACTION_SOURCE, FORUM_REACTION_V1_KEY, FORUM_REPLY_REACTION_KIND,
    FORUM_TOPIC_REACTION_KIND, ForumReactionSubjectProviderFactory,
};
#[cfg(feature = "server")]
pub use reply_create_transport::{ForumReplyCreateTransport, reply_create_audience_port_context};
#[cfg(feature = "server")]
pub use reply_read_transport::{
    ForumReplyReadOperation, ForumReplyReadTransport, reply_read_audience_port_context,
};
#[cfg(feature = "server")]
pub use search_projection::ForumSearchProjectionSourceFactory;
#[cfg(feature = "server")]
pub use services::moderation_report::ForumModerationReportService;
#[cfg(feature = "server")]
pub use services::{
    ApplyExactForumReplyTranslationInput, ApplyExactForumTopicTranslationInput, CategoryService,
    DEFAULT_FORUM_COUNTER_RECONCILIATION_LIMIT, FORUM_POSTING_POLICY_FACTS_CAPABILITY,
    FORUM_POSTING_POLICY_FACTS_CAPABILITY_UNAVAILABLE, FORUM_POSTING_POLICY_PRECEDENCE,
    ForkForumReplyBranchInput, ForumApprovedPostsFactPort, ForumAttachmentHoldDrift,
    ForumAttachmentHoldDriftKind, ForumAttachmentHoldReconciliationReport,
    ForumAttachmentHoldReconciliationService, ForumAttachmentRelationService,
    ForumCategoryAudiencePage, ForumCategoryAudiencePolicy, ForumCategoryAudiencePolicyLayer,
    ForumCategoryAudiencePolicyService, ForumCategoryAudienceReadService,
    ForumCategoryAudienceViewer, ForumCategoryAudienceVisibilityService,
    ForumCategoryModerationAudiencePolicy, ForumCategoryModerationAudiencePolicyLayer,
    ForumCategoryModerationAudiencePolicyService, ForumCategoryReplyCreateAudiencePolicy,
    ForumCategoryReplyCreateAudiencePolicyLayer, ForumCategoryReplyCreateAudiencePolicyService,
    ForumCategoryTopicCreateAudiencePolicy, ForumCategoryTopicCreateAudiencePolicyLayer,
    ForumCategoryTopicCreateAudiencePolicyService, ForumCategoryVisibilityPolicy,
    ForumCategoryVisibilityPolicyService, ForumCounterDrift, ForumCounterDriftKind,
    ForumCounterReconciliationReport, ForumCounterReconciliationService, ForumEventService,
    ForumMentionDrift, ForumMentionDriftKind, ForumMentionReconciliationReport,
    ForumMentionReconciliationService, ForumModerationAudienceAuthorization,
    ForumModerationAudienceAuthorizationService, ForumPostingAction, ForumPostingCandidateMetrics,
    ForumPostingPolicyCompositionRequest, ForumPostingPolicyDecision,
    ForumPostingPolicyDecisionReason, ForumPostingPolicyEvaluationInput,
    ForumPostingPolicyEvaluator, ForumPostingPolicyEvidence, ForumPostingPolicyFactKind,
    ForumPostingPolicyFacts, ForumPostingPolicyFactsComposer, ForumPostingPolicyMeasureUnit,
    ForumPostingPolicyOutcome, ForumPostingPolicyOwnerFactPort, ForumPostingPolicyOwnerFactRequest,
    ForumPostingPolicyOwnerFactResponse, ForumPostingPolicyOwnerFactValue, ForumPostingPolicyRules,
    ForumPostingPolicyUnavailableFact, ForumPostingTrustFactPort, ForumPostingWindowCount,
    ForumPostingWindowLimit, ForumPublicDiscoveryService, ForumQuoteCommandService,
    ForumQuoteContentReadService, ForumReadModelService, ForumRelationReadService,
    ForumReplyAudienceReadService, ForumReplyCreateAudienceAuthorization,
    ForumReplyCreateAudienceAuthorizationService, ForumReplyCreatesWindowFactPort,
    ForumReplyRangeMoveResult, ForumReplyRangeMoveService, ForumSearchCategoryAudienceScopeService,
    ForumSearchResultCandidate, ForumSearchResultCandidateKind,
    ForumSearchResultEligibilityService, ForumSettingsProviders, ForumSolutionDrift,
    ForumSolutionDriftKind, ForumSolutionReconciliationReport, ForumSolutionReconciliationService,
    ForumStorefrontReadStateService, ForumStorefrontUnreadTopic, ForumStorefrontUnreadTopicPage,
    ForumSubscriptionCursor, ForumSubscriptionDrift, ForumSubscriptionDriftKind,
    ForumSubscriptionReconciliationCursors, ForumSubscriptionReconciliationReport,
    ForumSubscriptionReconciliationService, ForumSubscriptionTargetKind,
    ForumTopicAudienceListService, ForumTopicAudiencePage, ForumTopicAudiencePolicy,
    ForumTopicAudiencePolicyService, ForumTopicAudienceReadService, ForumTopicAudienceViewer,
    ForumTopicAudienceVisibilityService, ForumTopicCanonicalResolution, ForumTopicCoverEdit,
    ForumTopicCoverScope, ForumTopicCoverSnapshot, ForumTopicCreateAudienceAuthorization,
    ForumTopicCreateAudienceAuthorizationService, ForumTopicCreatesWindowFactPort,
    ForumTopicFlexRuntime, ForumTopicForkResult, ForumTopicForkService,
    ForumTopicMergeAudienceReconciliationResult, ForumTopicMergeAudienceReconciliationService,
    ForumTopicMergeReadStateReconciliationResult, ForumTopicMergeReadStateReconciliationService,
    ForumTopicMergeResult, ForumTopicMergeService, ForumTopicMergeSubscriptionReconciliationResult,
    ForumTopicMergeSubscriptionReconciliationService, ForumTopicMergeTagReconciliationResult,
    ForumTopicMergeTagReconciliationService, ForumTopicMergeVoteReconciliationResult,
    ForumTopicMergeVoteReconciliationService, ForumTopicMoveResult, ForumTopicMoveService,
    ForumTopicReadPostingFactPort, ForumTopicReadState, ForumTopicReadStateService,
    ForumTopicReplyCreateAudiencePolicy, ForumTopicReplyCreateAudiencePolicyService,
    ForumTopicSplitResult, ForumTopicSplitService, ForumTopicUnreadSummary,
    ForumTopicVisibilityScope, ForumTopicVisibilityService, ForumUgcTranslationApplyError,
    ForumUgcTranslationApplyResult, ForumUserTrustAudienceFactsPort, ForumUserTrustChange,
    ForumUserTrustRevision, ForumUserTrustRevisionPage, ForumUserTrustService, ForumUserTrustState,
    ForumVisibilityScopedReadStateService, ForumWidgetContractService, ForumWidgetPreviewService,
    MAX_FORUM_COUNTER_RECONCILIATION_LIMIT, MAX_FORUM_POSTING_POLICY_FACTS,
    MAX_FORUM_POSTING_UNAVAILABLE_REASON_CODE_LENGTH, MAX_FORUM_REPLY_RANGE_MOVE_REASON_LEN,
    MAX_FORUM_REPLY_RANGE_MOVE_REPLIES, MAX_FORUM_SEARCH_RESULT_ELIGIBILITY_CANDIDATES,
    MAX_FORUM_TOPIC_CANONICAL_REDIRECT_HOPS, MAX_FORUM_TOPIC_FORK_BODY_ROWS,
    MAX_FORUM_TOPIC_FORK_MENTIONS, MAX_FORUM_TOPIC_FORK_QUOTES, MAX_FORUM_TOPIC_FORK_REASON_LEN,
    MAX_FORUM_TOPIC_FORK_RELATION_REVISIONS, MAX_FORUM_TOPIC_FORK_REPLIES,
    MAX_FORUM_TOPIC_FORK_REPLY_REVISIONS, MAX_FORUM_TOPIC_FORK_TITLE_LEN,
    MAX_FORUM_TOPIC_MERGE_AUDIENCE_REASON_LEN, MAX_FORUM_TOPIC_MERGE_READ_STATE_REASON_LEN,
    MAX_FORUM_TOPIC_MERGE_READ_STATES, MAX_FORUM_TOPIC_MERGE_REASON_LEN,
    MAX_FORUM_TOPIC_MERGE_REPLIES, MAX_FORUM_TOPIC_MERGE_SUBSCRIPTION_REASON_LEN,
    MAX_FORUM_TOPIC_MERGE_SUBSCRIPTIONS, MAX_FORUM_TOPIC_MERGE_TAG_REASON_LEN,
    MAX_FORUM_TOPIC_MERGE_TAGS, MAX_FORUM_TOPIC_MERGE_VOTE_REASON_LEN, MAX_FORUM_TOPIC_MERGE_VOTES,
    MAX_FORUM_TOPIC_MOVE_REASON_LEN, MAX_FORUM_TOPIC_SPLIT_REASON_LEN,
    MAX_FORUM_TOPIC_SPLIT_REPLIES, MAX_FORUM_TOPIC_SPLIT_TITLE_LEN, MAX_FORUM_TOPIC_TAGS,
    MAX_FORUM_TOPIC_VISIBILITY_CANDIDATES, MAX_FORUM_USER_TRUST_HISTORY_PAGE,
    MAX_FORUM_USER_TRUST_LEVEL, MarkForumTopicReadInput, MarkForumTopicsReadBatchInput,
    MarkForumTopicsReadBatchResult, MergeForumTopicInput, ModerationService,
    MoveForumReplyRangeInput, MoveForumTopicInput, ReconcileForumTopicMergeAudienceInput,
    ReconcileForumTopicMergeReadStatesInput, ReconcileForumTopicMergeSubscriptionsInput,
    ReconcileForumTopicMergeTagsInput, ReconcileForumTopicMergeVotesInput, ReplyService,
    RevisionService, SetForumCategoryAudiencePolicyInput,
    SetForumCategoryModerationAudiencePolicyInput, SetForumCategoryReplyCreateAudiencePolicyInput,
    SetForumCategoryTopicCreateAudiencePolicyInput, SetForumCategoryVisibilityPolicyInput,
    SetForumTopicAudiencePolicyInput, SetForumTopicReplyCreateAudiencePolicyInput,
    SetForumUserTrustInput, SharedForumPostingPolicyFactsComposer,
    SharedForumPostingPolicyOwnerFactPort, SplitForumTopicRepliesInput, SubscriptionService,
    TopicService, UserStatsService, VoteService,
};
#[cfg(feature = "server")]
pub use services::{
    BackfillForumTopicMergeRouteAliasesInput, FORUM_TOPIC_RENAMED_ROUTE_REASON,
    FORUM_TOPIC_ROUTE_SHORT_ID_LEN, ForumCategoryRouteDescriptor, ForumCategoryRouteDisposition,
    ForumCategoryRouteResolution, ForumCategoryRouteService, ForumTopicMergeRouteBackfillCursor,
    ForumTopicMergeRouteBackfillResult, ForumTopicMergeRouteBackfillService,
    ForumTopicRouteDescriptor, ForumTopicRouteDisposition, ForumTopicRouteResolution,
    ForumTopicRouteService, ForumTopicSlugRenameResult,
    MAX_FORUM_TOPIC_MERGE_ROUTE_BACKFILL_OPERATIONS, MAX_FORUM_TOPIC_ROUTE_ALIAS_REASON_LEN,
    MAX_FORUM_TOPIC_ROUTE_LOCALE_LEN, MAX_FORUM_TOPIC_ROUTE_SLUG_LEN, RenameForumTopicSlugInput,
};
#[cfg(feature = "server")]
pub use state_machine::{ReplyStatus, TopicStatus};
#[cfg(feature = "server")]
pub use subscription::{ForumDigestMode, ForumSubscriptionLevel, ForumSubscriptionPreferences};
#[cfg(feature = "server")]
pub use topic_create_transport::{ForumTopicCreateTransport, topic_create_audience_port_context};
#[cfg(feature = "server")]
pub use topic_read_transport::{
    ForumTopicReadOperation, ForumTopicReadTransport, topic_read_audience_port_context,
};
#[cfg(feature = "server")]
pub use visibility::ForumCategoryVisibility;

#[cfg(all(test, feature = "server"))]
mod contract_tests;

#[cfg(all(test, feature = "server"))]
#[path = "../tests/support/field_cache_fixture.rs"]
mod field_cache_test_support;
