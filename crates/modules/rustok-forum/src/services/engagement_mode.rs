use serde_json::Value;
use uuid::Uuid;

use rustok_api::{
    PortError, PortErrorKind, SharedStaticModuleSettingsReader,
    SharedStaticModuleSettingsTransactionReader, StaticModuleSettingsSnapshot,
};
use sea_orm::{
    DatabaseConnection, DatabaseTransaction, DbBackend, IsolationLevel, TransactionTrait,
};

use crate::error::{ForumError, ForumResult};

pub const FORUM_MODULE_SLUG: &str = "forum";
pub const FORUM_REACTIONS_MODULE_SLUG: &str = "reactions";
#[cfg(test)]
pub const FORUM_USE_REACTIONS_SETTING: &str = "use_reactions";

/// Settings-gated Forum writes must see the latest committed configuration
/// after acquiring the Modules gate, even if the deployment default is stronger.
pub(super) async fn begin_settings_write(
    db: &DatabaseConnection,
) -> ForumResult<DatabaseTransaction> {
    Ok(if db.get_database_backend() == DbBackend::Postgres {
        db.begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await?
    } else {
        db.begin().await?
    })
}

pub type ForumSettings = crate::dto::ForumModuleSettings;

#[derive(Clone, Default)]
pub struct ForumSettingsProviders {
    static_reader: Option<SharedStaticModuleSettingsReader>,
    transactional_reader: Option<SharedStaticModuleSettingsTransactionReader>,
}

impl ForumSettingsProviders {
    /// Preserve both host capabilities, including incomplete configurations.
    /// Only an actually empty pair denotes a default-only service; readers
    /// validate the capabilities needed for their operation at the owner boundary.
    pub fn from_optional_readers(
        static_reader: Option<SharedStaticModuleSettingsReader>,
        transactional_reader: Option<SharedStaticModuleSettingsTransactionReader>,
    ) -> Self {
        Self {
            static_reader,
            transactional_reader,
        }
    }

    pub fn with_static_readers(
        mut self,
        static_reader: SharedStaticModuleSettingsReader,
        transactional_reader: SharedStaticModuleSettingsTransactionReader,
    ) -> Self {
        self.static_reader = Some(static_reader);
        self.transactional_reader = Some(transactional_reader);
        self
    }

    /// Read-only consumers (SEO, Search) do not need a transactional settings port.
    pub fn with_static_reader(mut self, reader: SharedStaticModuleSettingsReader) -> Self {
        self.static_reader = Some(reader);
        self
    }

    /// One tenant-wide public discovery gate. An absent *reader* is not an absent
    /// settings row: without the owner capability we cannot safely decide whether
    /// a saved `false` exists. Do not apply the normal soft-default fallback here.
    pub async fn anonymous_reading_allowed(&self, tenant_id: Uuid) -> ForumResult<bool> {
        if self.static_reader.is_none() {
            return Err(ForumError::capability_unavailable(
                "static_module_settings",
                "FORUM_PUBLIC_SETTINGS_UNAVAILABLE",
            ));
        }
        Ok(self
            .module_settings(tenant_id)
            .await?
            .allow_anonymous_reading)
    }

    /// Quote reads require the anonymous policy and visibility inputs to be
    /// sampled inside the same database transaction. A default-only or
    /// incomplete settings composition is not proof of public admission.
    pub(crate) async fn anonymous_reading_allowed_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> ForumResult<bool> {
        if self.static_reader.is_none() || self.transactional_reader.is_none() {
            return Err(ForumError::capability_unavailable(
                "static_module_settings_transactional",
                "FORUM_PUBLIC_SETTINGS_UNAVAILABLE",
            ));
        }
        Ok(self
            .module_settings_in_tx(txn, tenant_id)
            .await?
            .allow_anonymous_reading)
    }

    fn static_settings_reader(&self) -> ForumResult<Option<&SharedStaticModuleSettingsReader>> {
        match (
            self.static_reader.as_ref(),
            self.transactional_reader.is_some(),
        ) {
            (Some(reader), _) => Ok(Some(reader)),
            (None, true) => Err(ForumError::capability_unavailable(
                "static_module_settings",
                "FORUM_STATIC_SETTINGS_UNAVAILABLE",
            )),
            (None, false) => Ok(None),
        }
    }

    // No readers means the explicit default-only service configuration. Once a
    // host supplies settings capabilities, an incomplete pair cannot be treated
    // as evidence that this tenant has no saved policy.
    fn transactional_settings_reader(
        &self,
    ) -> ForumResult<Option<&SharedStaticModuleSettingsTransactionReader>> {
        self.static_settings_reader()?;
        match (
            self.transactional_reader.as_ref(),
            self.static_reader.is_some(),
        ) {
            (Some(reader), _) => Ok(Some(reader)),
            (None, true) => Err(ForumError::capability_unavailable(
                "static_module_settings_transactional",
                "FORUM_TRANSACTIONAL_SETTINGS_UNAVAILABLE",
            )),
            (None, false) => Ok(None),
        }
    }

    /// Reads settings in the caller's transaction. A configured read-only
    /// provider must not silently replace stored policy with permissive defaults.
    /// Missing rows/disabled modules and explicit default-only services retain
    /// their existing defaults; either incomplete capability pair fails closed.
    pub(crate) async fn module_settings_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> ForumResult<ForumSettings> {
        let Some(reader) = self.transactional_settings_reader()? else {
            return Ok(ForumSettings::default());
        };
        let snapshot = reader
            .settings_in_tx(txn, tenant_id, FORUM_MODULE_SLUG)
            .await
            .map_err(map_port_error)?;
        settings_from_snapshot(snapshot)
    }

    /// Non-transactional variant of [`Self::module_settings_in_tx`] for read-before-write checks.
    pub(crate) async fn module_settings(&self, tenant_id: Uuid) -> ForumResult<ForumSettings> {
        let Some(reader) = self.static_settings_reader()? else {
            return Ok(ForumSettings::default());
        };
        let snapshot = reader
            .settings(tenant_id, FORUM_MODULE_SLUG)
            .await
            .map_err(map_port_error)?;
        settings_from_snapshot(snapshot)
    }

    /// Owner-resolved default for a topic list request with no explicit sort.
    pub async fn default_topic_order(
        &self,
        tenant_id: Uuid,
    ) -> ForumResult<crate::dto::ForumTopicListOrder> {
        let settings = self.module_settings(tenant_id).await?;
        parse_topic_order(&settings.default_topic_sort)
    }

    /// Page size for topic lists when a transport request omits `per_page`.
    /// Storefront surfaces resolve their page size through this accessor instead of
    /// freezing a constant, so one tenant setting governs REST, GraphQL and widgets.
    pub async fn default_topics_per_page(&self, tenant_id: Uuid) -> ForumResult<u64> {
        let settings = self.module_settings(tenant_id).await?;
        Ok(crate::dto::bounded_forum_read_limit(Some(u64::from(
            settings.topics_per_page,
        ))))
    }

    /// Page size for reply lists when a transport request omits `per_page`.
    /// Consumers that build owner filters directly (no transport default to fall back
    /// on) resolve the page size here so `replies_per_page` is never bypassed.
    pub async fn default_replies_per_page(&self, tenant_id: Uuid) -> ForumResult<u64> {
        let settings = self.module_settings(tenant_id).await?;
        Ok(crate::dto::bounded_forum_read_limit(Some(u64::from(
            settings.replies_per_page,
        ))))
    }
}

fn parse_topic_order(value: &str) -> ForumResult<crate::dto::ForumTopicListOrder> {
    match value {
        "latest_reply" => Ok(crate::dto::ForumTopicListOrder::Latest),
        "top" => Ok(crate::dto::ForumTopicListOrder::Top),
        _ => Err(ForumError::Validation(
            "Forum default_topic_sort must be 'latest_reply' or 'top'".to_string(),
        )),
    }
}

#[cfg(test)]
mod topic_sort_tests {
    use super::parse_topic_order;
    use crate::dto::ForumTopicListOrder;

    #[test]
    fn tenant_sort_mapping_matches_the_canonical_list_orders() {
        let defaults = crate::dto::ForumModuleSettings::default();
        assert_eq!(
            parse_topic_order(&defaults.default_topic_sort).unwrap(),
            ForumTopicListOrder::Latest
        );
        assert_eq!(parse_topic_order("top").unwrap(), ForumTopicListOrder::Top);
    }

    #[test]
    fn unsupported_sort_is_not_silently_accepted() {
        for bad in [
            "oldest",
            "popular",
            "created_at",
            "votes",
            "views",
            "",
            "TOP",
        ] {
            assert!(parse_topic_order(bad).is_err(), "unexpected sort: {bad}");
        }
    }

    #[test]
    fn manifest_options_match_executable_sort_orders() {
        let manifest = include_str!("../../rustok-module.toml");
        let entry = manifest
            .lines()
            .find(|line| line.starts_with("default_topic_sort = "))
            .expect("default_topic_sort setting must be declared");
        assert!(
            entry.contains("options = [\"latest_reply\", \"top\"]"),
            "manifest sort choices must match the canonical list orders"
        );
    }
}

/// A disabled Forum module, or a missing row, yields the default settings.
fn settings_from_snapshot(
    snapshot: Option<StaticModuleSettingsSnapshot>,
) -> ForumResult<ForumSettings> {
    match snapshot {
        Some(snapshot) if snapshot.enabled == Some(true) => {
            Ok(parse_forum_settings(&snapshot.settings)?.unwrap_or_default())
        }
        _ => Ok(ForumSettings::default()),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForumEngagementMode {
    InternalVotes,
    Reactions,
}

impl ForumEngagementMode {
    pub async fn resolve(providers: &ForumSettingsProviders, tenant_id: Uuid) -> ForumResult<Self> {
        let Some(reader) = providers.static_settings_reader()? else {
            return Ok(Self::InternalVotes);
        };

        let forum_snapshot = reader
            .settings(tenant_id, FORUM_MODULE_SLUG)
            .await
            .map_err(map_port_error)?;

        let forum_settings = if forum_snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.enabled == Some(true))
        {
            forum_snapshot
                .as_ref()
                .map(|snapshot| parse_forum_settings(&snapshot.settings))
                .transpose()?
                .flatten()
                .unwrap_or_default()
        } else {
            ForumSettings::default()
        };

        if !forum_settings.use_reactions {
            return Ok(Self::InternalVotes);
        }

        let reactions_enabled = reader
            .settings(tenant_id, FORUM_REACTIONS_MODULE_SLUG)
            .await
            .map_err(map_port_error)?
            .is_some_and(|snapshot| snapshot.enabled == Some(true));

        Self::from_parts(true, reactions_enabled)
    }

    pub async fn resolve_in_tx(
        providers: &ForumSettingsProviders,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> ForumResult<Self> {
        let forum_settings = providers.module_settings_in_tx(txn, tenant_id).await?;

        if !forum_settings.use_reactions {
            return Ok(Self::InternalVotes);
        }

        let Some(reader) = providers.transactional_reader.as_ref() else {
            return Ok(Self::InternalVotes);
        };
        let reactions_enabled = reader
            .settings_in_tx(txn, tenant_id, FORUM_REACTIONS_MODULE_SLUG)
            .await
            .map_err(map_port_error)?
            .is_some_and(|snapshot| snapshot.enabled == Some(true));

        Self::from_parts(true, reactions_enabled)
    }

    fn from_parts(use_reactions: bool, reactions_enabled: bool) -> ForumResult<Self> {
        if !use_reactions {
            return Ok(Self::InternalVotes);
        }

        if reactions_enabled {
            Ok(Self::Reactions)
        } else {
            Err(ForumError::capability_unavailable(
                "reactions",
                "FORUM_REACTIONS_CAPABILITY_UNAVAILABLE",
            ))
        }
    }

    pub fn require_internal_voting(self) -> ForumResult<()> {
        match self {
            Self::InternalVotes => Ok(()),
            Self::Reactions => Err(ForumError::InternalVotingDisabled),
        }
    }

    pub fn uses_reactions(self) -> bool {
        matches!(self, Self::Reactions)
    }

    pub fn is_internal_voting(self) -> bool {
        matches!(self, Self::InternalVotes)
    }
}

fn parse_forum_settings(value: &Value) -> ForumResult<Option<ForumSettings>> {
    let settings = serde_json::from_value::<ForumSettings>(value.clone()).map_err(|error| {
        ForumError::Validation(format!("Forum module settings are invalid: {error}"))
    })?;
    settings.validate().map_err(|error| {
        ForumError::Validation(format!("Forum module settings are invalid: {error}"))
    })?;
    Ok(Some(settings))
}

fn map_port_error(error: PortError) -> ForumError {
    match error.kind {
        PortErrorKind::Unavailable | PortErrorKind::Timeout => ForumError::capability_failure(
            "static_module_settings",
            error.code,
            "Static module settings are temporarily unavailable",
            true,
        ),
        PortErrorKind::InvariantViolation => ForumError::Internal(rustok_core::Error::Internal(
            "Static module settings violated an owner invariant".to_string(),
        )),
        PortErrorKind::Validation
        | PortErrorKind::NotFound
        | PortErrorKind::Conflict
        | PortErrorKind::Forbidden => ForumError::Validation(
            "Static module settings request was rejected by its owner".to_string(),
        ),
    }
}

/// Test-only providers that keep the module defaults but set both posting cooldowns to `0`.
/// Tests that create several posts by one author, and are not about the cooldown, use this so the
/// soft-default cooldown does not reject the second create. Integration tests use the matching
/// helper in `tests/support/posting_cooldown.rs`.
#[cfg(test)]
pub(crate) fn providers_without_posting_cooldown() -> ForumSettingsProviders {
    use async_trait::async_trait;
    use rustok_api::{
        PortError, SharedStaticModuleSettingsReader, SharedStaticModuleSettingsTransactionReader,
        StaticModuleSettingsReader, StaticModuleSettingsTransactionReader,
    };
    use std::sync::Arc;

    struct ZeroCooldownSettings;

    fn snapshot(module_slug: &str) -> Option<StaticModuleSettingsSnapshot> {
        Some(StaticModuleSettingsSnapshot {
            enabled: Some(module_slug == FORUM_MODULE_SLUG),
            settings: serde_json::json!({
                "rate_limit_new_topic_seconds": 0,
                "rate_limit_new_reply_seconds": 0,
            }),
        })
    }

    #[async_trait]
    impl StaticModuleSettingsReader for ZeroCooldownSettings {
        async fn settings(
            &self,
            _tenant_id: Uuid,
            module_slug: &str,
        ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
            Ok(snapshot(module_slug))
        }
    }

    #[async_trait]
    impl StaticModuleSettingsTransactionReader for ZeroCooldownSettings {
        async fn settings_in_tx(
            &self,
            _txn: &DatabaseTransaction,
            _tenant_id: Uuid,
            module_slug: &str,
        ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
            Ok(snapshot(module_slug))
        }
    }

    let reader = Arc::new(ZeroCooldownSettings);
    ForumSettingsProviders::default().with_static_readers(
        SharedStaticModuleSettingsReader(reader.clone()),
        SharedStaticModuleSettingsTransactionReader(reader),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use rustok_api::{
        PortError, SharedStaticModuleSettingsReader, SharedStaticModuleSettingsTransactionReader,
        StaticModuleSettingsReader, StaticModuleSettingsSnapshot,
        StaticModuleSettingsTransactionReader,
    };
    use sea_orm::DatabaseTransaction;
    use uuid::Uuid;

    use super::{FORUM_USE_REACTIONS_SETTING, ForumEngagementMode, ForumSettingsProviders};

    struct EmptySettingsReader;

    #[async_trait]
    impl StaticModuleSettingsReader for EmptySettingsReader {
        async fn settings(
            &self,
            _tenant_id: Uuid,
            _module_slug: &str,
        ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
            Ok(None)
        }
    }

    #[async_trait]
    impl StaticModuleSettingsTransactionReader for EmptySettingsReader {
        async fn settings_in_tx(
            &self,
            _txn: &DatabaseTransaction,
            _tenant_id: Uuid,
            _module_slug: &str,
        ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
            Ok(None)
        }
    }

    fn providers() -> ForumSettingsProviders {
        let reader = Arc::new(EmptySettingsReader);
        ForumSettingsProviders::default().with_static_readers(
            SharedStaticModuleSettingsReader(reader.clone()),
            SharedStaticModuleSettingsTransactionReader(reader),
        )
    }

    #[test]
    fn transactional_policy_distinguishes_default_only_paired_and_read_only_providers() {
        assert!(
            ForumSettingsProviders::default()
                .transactional_settings_reader()
                .unwrap()
                .is_none()
        );
        assert!(
            providers()
                .transactional_settings_reader()
                .unwrap()
                .is_some()
        );
        let read_only = ForumSettingsProviders::default().with_static_reader(
            SharedStaticModuleSettingsReader(Arc::new(EmptySettingsReader)),
        );
        let error = match read_only.transactional_settings_reader() {
            Err(error) => error,
            Ok(_) => {
                panic!("configured settings must not fall back without the transactional reader")
            }
        };
        assert_eq!(
            error.stable_code(),
            "FORUM_TRANSACTIONAL_SETTINGS_UNAVAILABLE"
        );
    }

    #[test]
    fn optional_reader_assembly_preserves_all_four_capability_states() {
        for has_static in [false, true] {
            for has_transactional in [false, true] {
                let reader = Arc::new(EmptySettingsReader);
                let settings = ForumSettingsProviders::from_optional_readers(
                    has_static.then(|| SharedStaticModuleSettingsReader(reader.clone())),
                    has_transactional.then(|| SharedStaticModuleSettingsTransactionReader(reader)),
                );
                assert_eq!(settings.static_reader.is_some(), has_static);
                assert_eq!(settings.transactional_reader.is_some(), has_transactional);
                if !has_static && has_transactional {
                    assert_eq!(
                        settings
                            .static_settings_reader()
                            .expect_err("static reader is required")
                            .stable_code(),
                        "FORUM_STATIC_SETTINGS_UNAVAILABLE"
                    );
                    assert_eq!(
                        settings
                            .transactional_settings_reader()
                            .expect_err("partial configuration cannot write")
                            .stable_code(),
                        "FORUM_STATIC_SETTINGS_UNAVAILABLE"
                    );
                } else {
                    assert!(settings.static_settings_reader().is_ok());
                    assert_eq!(
                        settings.transactional_settings_reader().is_ok(),
                        !has_static || has_transactional
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn transaction_only_configuration_cannot_be_read_as_default_policy() {
        let settings = ForumSettingsProviders::from_optional_readers(
            None,
            Some(SharedStaticModuleSettingsTransactionReader(Arc::new(
                EmptySettingsReader,
            ))),
        );
        assert_eq!(
            settings
                .module_settings(Uuid::new_v4())
                .await
                .unwrap_err()
                .stable_code(),
            "FORUM_STATIC_SETTINGS_UNAVAILABLE"
        );
        assert_eq!(
            ForumEngagementMode::resolve(&settings, Uuid::new_v4())
                .await
                .unwrap_err()
                .stable_code(),
            "FORUM_STATIC_SETTINGS_UNAVAILABLE",
            "engagement reads must not turn a partial pair into internal-vote defaults"
        );
    }

    #[tokio::test]
    async fn read_only_provider_remains_usable_for_nontransactional_reads() {
        let read_only = ForumSettingsProviders::default().with_static_reader(
            SharedStaticModuleSettingsReader(Arc::new(EmptySettingsReader)),
        );
        assert_eq!(
            read_only
                .module_settings(Uuid::new_v4())
                .await
                .unwrap()
                .max_edit_window_minutes,
            0
        );
        assert_eq!(
            ForumEngagementMode::resolve(&read_only, Uuid::new_v4())
                .await
                .unwrap(),
            ForumEngagementMode::InternalVotes
        );
    }

    #[tokio::test]
    async fn forum_defaults_to_internal_votes_without_an_override() {
        let mode = ForumEngagementMode::resolve(&providers(), Uuid::new_v4())
            .await
            .expect("mode");

        assert_eq!(mode, ForumEngagementMode::InternalVotes);
    }

    struct AnonymousSettingsReader {
        closed_tenant: Uuid,
    }

    #[async_trait]
    impl StaticModuleSettingsReader for AnonymousSettingsReader {
        async fn settings(
            &self,
            tenant_id: Uuid,
            module_slug: &str,
        ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
            assert_eq!(module_slug, "forum");
            Ok(Some(StaticModuleSettingsSnapshot {
                enabled: Some(true),
                settings: serde_json::json!({ "allow_anonymous_reading": tenant_id != self.closed_tenant }),
            }))
        }
    }

    #[tokio::test]
    async fn anonymous_discovery_uses_saved_tenant_flag_and_requires_owner_reader() {
        let closed_tenant = Uuid::new_v4();
        let open_tenant = Uuid::new_v4();
        assert!(
            ForumSettingsProviders::default()
                .anonymous_reading_allowed(closed_tenant)
                .await
                .is_err(),
            "a missing settings reader cannot grant public access"
        );
        assert!(
            providers()
                .anonymous_reading_allowed(open_tenant)
                .await
                .unwrap(),
            "a functioning reader with no saved row uses the soft default"
        );

        let settings = ForumSettingsProviders::default().with_static_reader(
            SharedStaticModuleSettingsReader(Arc::new(AnonymousSettingsReader { closed_tenant })),
        );
        assert!(
            !settings
                .anonymous_reading_allowed(closed_tenant)
                .await
                .unwrap()
        );
        assert!(
            settings
                .anonymous_reading_allowed(open_tenant)
                .await
                .unwrap()
        );
    }

    #[test]
    fn forum_setting_name_is_canonical() {
        assert_eq!(FORUM_USE_REACTIONS_SETTING, "use_reactions");
    }

    #[test]
    fn forum_setting_selects_reactions_only_when_shared_module_is_enabled() {
        assert_eq!(
            ForumEngagementMode::from_parts(false, true).expect("internal voting"),
            ForumEngagementMode::InternalVotes
        );
        assert_eq!(
            ForumEngagementMode::from_parts(true, true).expect("reactions"),
            ForumEngagementMode::Reactions
        );
        assert!(
            ForumEngagementMode::from_parts(true, false).is_err(),
            "selecting reactions without the shared module must fail closed"
        );
    }
}
