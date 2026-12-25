use sea_orm::{ConnectionTrait, DatabaseConnection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::services::channel_service::{ChannelLookup, ChannelLookupSelector};
use crate::{ChannelDetailResponse, ChannelResult, ChannelService, ChannelTargetType};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TargetSurface {
    #[default]
    Http,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelResolutionOrigin {
    HeaderId,
    HeaderSlug,
    Query,
    Host,
    Policy,
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionStage {
    HeaderId,
    HeaderSlug,
    Query,
    Host,
    Policy,
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionOutcome {
    Matched,
    Miss,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolutionTraceStep {
    pub stage: ResolutionStage,
    pub outcome: ResolutionOutcome,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RequestFacts {
    pub tenant_id: Uuid,
    pub surface: TargetSurface,
    pub header_channel_id: Option<Uuid>,
    pub header_channel_slug: Option<String>,
    pub query_channel_slug: Option<String>,
    pub host: Option<String>,
    pub oauth_app_id: Option<Uuid>,
    pub locale: Option<String>,
    /// Tenant fallback captured with the request for stable localized cache values.
    #[serde(default)]
    pub name_fallback_locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolutionDecision {
    pub detail: Option<ChannelDetailResponse>,
    pub source: Option<ChannelResolutionOrigin>,
    pub trace: Vec<ResolutionTraceStep>,
}

impl ResolutionDecision {
    fn matched(
        detail: ChannelDetailResponse,
        source: ChannelResolutionOrigin,
        trace: Vec<ResolutionTraceStep>,
    ) -> Self {
        Self {
            detail: Some(detail),
            source: Some(source),
            trace,
        }
    }

    fn unresolved(trace: Vec<ResolutionTraceStep>) -> Self {
        Self {
            detail: None,
            source: None,
            trace,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChannelResolver {
    service: ChannelService,
}

impl ChannelResolver {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            service: ChannelService::new(db),
        }
    }

    pub async fn resolve(&self, facts: &RequestFacts) -> ChannelResult<ResolutionDecision> {
        let service = match facts
            .locale
            .as_deref()
            .and_then(|locale| rustok_api::RuntimeLocale::new(locale).ok())
        {
            Some(locale) => self.service.clone().with_effective_locale(locale),
            None => self.service.clone(),
        };
        let service = match facts
            .name_fallback_locale
            .as_deref()
            .and_then(|locale| rustok_api::TenantLocale::new(locale).ok())
        {
            Some(locale) => service.with_name_fallback_locale(locale),
            None => service,
        };
        if facts.tenant_id.is_nil() {
            let trace = vec![ResolutionTraceStep {
                stage: ResolutionStage::Default,
                outcome: ResolutionOutcome::Rejected,
                detail: "RequestFacts has a nil tenant_id".to_string(),
            }];
            return Ok(ResolutionDecision::unresolved(trace));
        }

        let txn = service.begin_resolution_snapshot().await?;
        let decision = Self { service }.resolve_on(&txn, facts).await?;
        txn.commit().await?;
        Ok(decision)
    }

    async fn resolve_on(
        &self,
        db: &impl ConnectionTrait,
        facts: &RequestFacts,
    ) -> ChannelResult<ResolutionDecision> {
        let mut trace = Vec::new();

        if let Some(channel_id) = facts.header_channel_id {
            if channel_id.is_nil() {
                trace.push(ResolutionTraceStep {
                    stage: ResolutionStage::HeaderId,
                    outcome: ResolutionOutcome::Rejected,
                    detail: "X-Channel-ID header is a nil UUID".to_string(),
                });
            } else {
                // An unknown selector is a client mistake in the *selector*, not a
                // server failure: it must fall through to the remaining stages (and
                // ultimately to the tenant default) exactly like an unknown slug,
                // instead of failing the whole request with a `500`.
                match self
                    .service
                    .lookup_channel_detail_on(
                        db,
                        facts.tenant_id,
                        ChannelLookupSelector::Id(channel_id),
                        false,
                    )
                    .await?
                {
                    ChannelLookup::Inactive => trace.push(ResolutionTraceStep {
                        stage: ResolutionStage::HeaderId,
                        outcome: ResolutionOutcome::Rejected,
                        detail: format!("Channel '{channel_id}' is inactive"),
                    }),
                    ChannelLookup::Found(detail) => {
                        trace.push(ResolutionTraceStep {
                            stage: ResolutionStage::HeaderId,
                            outcome: ResolutionOutcome::Matched,
                            detail: format!("Matched channel '{}'", detail.channel.slug),
                        });
                        return Ok(ResolutionDecision::matched(
                            *detail,
                            ChannelResolutionOrigin::HeaderId,
                            trace,
                        ));
                    }
                    ChannelLookup::Missing => trace.push(ResolutionTraceStep {
                        stage: ResolutionStage::HeaderId,
                        outcome: ResolutionOutcome::Miss,
                        detail: format!("No channel found for id '{channel_id}'"),
                    }),
                }
            }
        } else {
            trace.push(ResolutionTraceStep {
                stage: ResolutionStage::HeaderId,
                outcome: ResolutionOutcome::Miss,
                detail: "No X-Channel-ID header on request".to_string(),
            });
        }

        if let Some(raw_slug) = facts.header_channel_slug.as_deref() {
            let slug = raw_slug.trim();
            if slug.is_empty() {
                trace.push(ResolutionTraceStep {
                    stage: ResolutionStage::HeaderSlug,
                    outcome: ResolutionOutcome::Rejected,
                    detail: "X-Channel-Slug header is blank".to_string(),
                });
            } else {
                match self
                    .service
                    .lookup_channel_detail_on(
                        db,
                        facts.tenant_id,
                        ChannelLookupSelector::Slug(slug),
                        false,
                    )
                    .await?
                {
                    ChannelLookup::Found(detail) => {
                        trace.push(ResolutionTraceStep {
                            stage: ResolutionStage::HeaderSlug,
                            outcome: ResolutionOutcome::Matched,
                            detail: format!("Matched channel '{slug}'"),
                        });
                        return Ok(ResolutionDecision::matched(
                            *detail,
                            ChannelResolutionOrigin::HeaderSlug,
                            trace,
                        ));
                    }
                    ChannelLookup::Inactive => trace.push(ResolutionTraceStep {
                        stage: ResolutionStage::HeaderSlug,
                        outcome: ResolutionOutcome::Rejected,
                        detail: format!("Channel '{slug}' is inactive"),
                    }),
                    ChannelLookup::Missing => trace.push(ResolutionTraceStep {
                        stage: ResolutionStage::HeaderSlug,
                        outcome: ResolutionOutcome::Miss,
                        detail: format!("No channel found for slug '{slug}'"),
                    }),
                }
            }
        } else {
            trace.push(ResolutionTraceStep {
                stage: ResolutionStage::HeaderSlug,
                outcome: ResolutionOutcome::Miss,
                detail: "No X-Channel-Slug header on request".to_string(),
            });
        }

        if let Some(raw_slug) = facts.query_channel_slug.as_deref() {
            let slug = raw_slug.trim();
            if slug.is_empty() {
                trace.push(ResolutionTraceStep {
                    stage: ResolutionStage::Query,
                    outcome: ResolutionOutcome::Rejected,
                    detail: "Query channel slug is blank".to_string(),
                });
            } else {
                match self
                    .service
                    .lookup_channel_detail_on(
                        db,
                        facts.tenant_id,
                        ChannelLookupSelector::Slug(slug),
                        false,
                    )
                    .await?
                {
                    ChannelLookup::Found(detail) => {
                        trace.push(ResolutionTraceStep {
                            stage: ResolutionStage::Query,
                            outcome: ResolutionOutcome::Matched,
                            detail: format!("Matched channel '{slug}'"),
                        });
                        return Ok(ResolutionDecision::matched(
                            *detail,
                            ChannelResolutionOrigin::Query,
                            trace,
                        ));
                    }
                    ChannelLookup::Inactive => trace.push(ResolutionTraceStep {
                        stage: ResolutionStage::Query,
                        outcome: ResolutionOutcome::Rejected,
                        detail: format!("Channel '{slug}' is inactive"),
                    }),
                    ChannelLookup::Missing => trace.push(ResolutionTraceStep {
                        stage: ResolutionStage::Query,
                        outcome: ResolutionOutcome::Miss,
                        detail: format!("No channel found for slug '{slug}'"),
                    }),
                }
            }
        } else {
            trace.push(ResolutionTraceStep {
                stage: ResolutionStage::Query,
                outcome: ResolutionOutcome::Miss,
                detail: "No query channel selector on request".to_string(),
            });
        }

        if let Some(host) = facts.host.as_deref() {
            if let Some(normalized) = ChannelTargetType::WebDomain.normalize_value(host) {
                if let Some(detail) = self
                    .service
                    .get_channel_by_canonical_host_on(db, facts.tenant_id, normalized.as_str())
                    .await?
                {
                    trace.push(ResolutionTraceStep {
                        stage: ResolutionStage::Host,
                        outcome: ResolutionOutcome::Matched,
                        detail: format!("Matched host target '{normalized}'"),
                    });
                    return Ok(ResolutionDecision::matched(
                        detail,
                        ChannelResolutionOrigin::Host,
                        trace,
                    ));
                }

                trace.push(ResolutionTraceStep {
                    stage: ResolutionStage::Host,
                    outcome: ResolutionOutcome::Miss,
                    detail: format!("No host target matched '{normalized}'"),
                });
            } else {
                trace.push(ResolutionTraceStep {
                    stage: ResolutionStage::Host,
                    outcome: ResolutionOutcome::Rejected,
                    detail: format!("Host value '{host}' is not a valid canonical web_domain"),
                });
            }
        } else {
            trace.push(ResolutionTraceStep {
                stage: ResolutionStage::Host,
                outcome: ResolutionOutcome::Miss,
                detail: "No host value on request".to_string(),
            });
        }

        if let Some(decision) = self.resolve_policies(db, facts, &mut trace).await? {
            return Ok(decision);
        }

        if let Some(detail) = self
            .service
            .get_default_channel_on(db, facts.tenant_id)
            .await?
        {
            trace.push(ResolutionTraceStep {
                stage: ResolutionStage::Default,
                outcome: ResolutionOutcome::Matched,
                detail: format!("Using explicit tenant default '{}'", detail.channel.slug),
            });
            return Ok(ResolutionDecision::matched(
                detail,
                ChannelResolutionOrigin::Default,
                trace,
            ));
        }

        trace.push(ResolutionTraceStep {
            stage: ResolutionStage::Default,
            outcome: ResolutionOutcome::Miss,
            detail: "Tenant has no explicit default channel".to_string(),
        });

        Ok(ResolutionDecision::unresolved(trace))
    }

    async fn resolve_policies(
        &self,
        db: &impl ConnectionTrait,
        facts: &RequestFacts,
        trace: &mut Vec<ResolutionTraceStep>,
    ) -> ChannelResult<Option<ResolutionDecision>> {
        let rules = self
            .service
            .list_active_resolution_rules_on(db, facts.tenant_id)
            .await?;

        if rules.is_empty() {
            trace.push(ResolutionTraceStep {
                stage: ResolutionStage::Policy,
                outcome: ResolutionOutcome::Miss,
                detail:
                    "No tenant-scoped typed resolution policies are configured yet after built-in target slices."
                        .to_string(),
            });
            return Ok(None);
        }

        for rule in rules {
            if rule.definition.action_channel_id() != rule.action_channel_id {
                trace.push(ResolutionTraceStep {
                    stage: ResolutionStage::Policy,
                    outcome: ResolutionOutcome::Rejected,
                    detail: format!(
                        "Policy rule '{}' in set '{}' has an inconsistent action channel",
                        rule.id, rule.policy_set_slug
                    ),
                });
                continue;
            }
            if rule.definition.has_invalid_runtime_locale() {
                trace.push(ResolutionTraceStep {
                    stage: ResolutionStage::Policy,
                    outcome: ResolutionOutcome::Rejected,
                    detail: format!(
                        "Policy rule '{}' in set '{}' has an invalid runtime locale predicate",
                        rule.id, rule.policy_set_slug
                    ),
                });
                continue;
            }

            if !rule.definition.matches(facts) {
                trace.push(ResolutionTraceStep {
                    stage: ResolutionStage::Policy,
                    outcome: ResolutionOutcome::Miss,
                    detail: format!(
                        "Policy rule '{}' in set '{}' did not match request facts",
                        rule.id, rule.policy_set_slug
                    ),
                });
                continue;
            }

            let detail = match self
                .service
                .lookup_channel_detail_on(
                    db,
                    facts.tenant_id,
                    ChannelLookupSelector::Id(rule.action_channel_id),
                    false,
                )
                .await?
            {
                ChannelLookup::Found(detail) => *detail,
                ChannelLookup::Missing => {
                    trace.push(ResolutionTraceStep {
                        stage: ResolutionStage::Policy,
                        outcome: ResolutionOutcome::Rejected,
                        detail: format!(
                            "Policy rule '{}' in set '{}' resolved to an unavailable channel",
                            rule.id, rule.policy_set_slug
                        ),
                    });
                    continue;
                }
                ChannelLookup::Inactive => {
                    trace.push(ResolutionTraceStep {
                        stage: ResolutionStage::Policy,
                        outcome: ResolutionOutcome::Rejected,
                        detail: format!(
                            "Policy rule '{}' in set '{}' resolved to an inactive channel",
                            rule.id, rule.policy_set_slug
                        ),
                    });
                    continue;
                }
            };

            trace.push(ResolutionTraceStep {
                stage: ResolutionStage::Policy,
                outcome: ResolutionOutcome::Matched,
                detail: format!(
                    "Policy rule '{}' in set '{}' matched channel '{}'",
                    rule.id, rule.policy_set_slug, detail.channel.slug
                ),
            });
            return Ok(Some(ResolutionDecision::matched(
                detail,
                ChannelResolutionOrigin::Policy,
                trace.clone(),
            )));
        }

        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChannelResolutionOrigin, ChannelResolver, RequestFacts, ResolutionOutcome, ResolutionStage,
    };
    use crate::{
        ChannelResolutionRuleDefinition, CreateChannelInput, CreateChannelResolutionPolicySetInput,
        CreateChannelResolutionRuleInput, CreateChannelTargetInput, ResolutionAction,
        ResolutionPredicate, migrations,
    };
    use rustok_test_utils::setup_test_db;
    use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
    use sea_orm_migration::SchemaManager;
    use uuid::Uuid;

    fn selected_channel_service(db: DatabaseConnection) -> crate::ChannelService {
        crate::ChannelService::new(db).with_oauth_reference(Some(
            rustok_auth::in_process_oauth_application_reference_port(),
        ))
    }

    async fn setup_channel_db() -> DatabaseConnection {
        let db = setup_test_db().await;
        db.execute_raw(Statement::from_string(
            db.get_database_backend(),
            r#"
            CREATE TABLE tenants (
                id TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                slug TEXT NOT NULL UNIQUE,
                domain TEXT NULL UNIQUE,
                settings TEXT NOT NULL DEFAULT '{}',
                default_locale TEXT NOT NULL DEFAULT 'en',
                is_active BOOLEAN NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )
            "#,
        ))
        .await
        .expect("tenants table should exist for channel foreign keys");
        db.execute_raw(Statement::from_string(
            db.get_database_backend(),
            r#"
            CREATE TABLE oauth_apps (
                id TEXT PRIMARY KEY NOT NULL,
                tenant_id TEXT NOT NULL,
                name TEXT NOT NULL,
                slug TEXT NOT NULL,
                app_type TEXT NOT NULL DEFAULT 'machine',
                is_active BOOLEAN NOT NULL DEFAULT 1,
                revoked_at TEXT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )
            "#,
        ))
        .await
        .expect("oauth_apps table should exist for channel foreign keys");
        let manager = SchemaManager::new(&db);
        for migration in migrations::migrations() {
            migration
                .up(&manager)
                .await
                .expect("channel migration should apply");
        }
        db
    }

    async fn seed_tenant(db: &DatabaseConnection, tenant_id: Uuid, slug: &str) {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO tenants (id, name, slug, settings, default_locale, is_active, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [
                tenant_id.into(),
                format!("{slug} tenant").into(),
                slug.to_string().into(),
                "{}".to_string().into(),
                "en".to_string().into(),
                true.into(),
            ],
        ))
        .await
        .expect("tenant should be inserted");
    }

    async fn create_channel(db: &DatabaseConnection, tenant_id: Uuid, slug: &str) -> Uuid {
        selected_channel_service(db.clone())
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: slug.to_string(),
                name: slug.to_string(),
                settings: None,
            })
            .await
            .expect("channel should be created")
            .id
    }

    async fn add_web_target(db: &DatabaseConnection, channel_id: Uuid, host: &str) {
        selected_channel_service(db.clone())
            .add_target(
                channel_id,
                CreateChannelTargetInput {
                    target_type: "web_domain".to_string(),
                    value: host.to_string(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .expect("target should be created");
    }

    async fn add_policy_rule(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        channel_id: Uuid,
        predicates: Vec<ResolutionPredicate>,
    ) {
        let service = selected_channel_service(db.clone());
        let policy_set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "default".to_string(),
                name: "Default".to_string(),
                is_active: true,
            })
            .await
            .expect("policy set should be created");
        service
            .create_resolution_rule(
                policy_set.id,
                CreateChannelResolutionRuleInput {
                    priority: 10,
                    is_active: true,
                    definition: ChannelResolutionRuleDefinition {
                        predicates,
                        action: ResolutionAction::ResolveToChannel { channel_id },
                    },
                },
            )
            .await
            .expect("policy rule should be created");
    }

    #[tokio::test]
    async fn foreign_header_id_is_a_miss_before_hydrating_names() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "local").await;
        seed_tenant(&db, other_tenant, "foreign").await;
        let foreign = create_channel(&db, other_tenant, "foreign").await;
        let target = create_channel(&db, tenant_id, "local").await;

        // A corrupt foreign locale must not be loaded by this tenant's route.
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE tenants SET default_locale = ? WHERE id = ?",
            ["und".into(), other_tenant.into()],
        ))
        .await
        .expect("isolation fixture");
        let resolver = ChannelResolver::new(db);
        for selector in [foreign, Uuid::new_v4()] {
            let decision = resolver
                .resolve(&RequestFacts {
                    tenant_id,
                    header_channel_id: Some(selector),
                    header_channel_slug: Some("local".into()),
                    ..Default::default()
                })
                .await
                .expect("foreign and unknown ids must both fall through");
            assert_eq!(decision.source, Some(ChannelResolutionOrigin::HeaderSlug));
            assert_eq!(
                decision.detail.expect("resolved local channel").channel.id,
                target
            );
            assert_eq!(decision.trace[0].stage, ResolutionStage::HeaderId);
            assert_eq!(decision.trace[0].outcome, ResolutionOutcome::Miss);
        }
    }

    #[tokio::test]
    async fn unavailable_explicit_channel_and_inactive_rule_do_not_stop_resolution() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let _default = create_channel(&db, tenant_id, "default").await;
        let inactive_id = create_channel(&db, tenant_id, "inactive").await;
        let active_id = create_channel(&db, tenant_id, "policy-active").await;
        let service = selected_channel_service(db.clone());
        let set = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "policy".into(),
                name: "Policy".into(),
                is_active: true,
            })
            .await
            .expect("active set");
        for (priority, channel_id) in [(10, inactive_id), (20, active_id)] {
            service
                .create_resolution_rule(
                    set.id,
                    CreateChannelResolutionRuleInput {
                        priority,
                        is_active: true,
                        definition: ChannelResolutionRuleDefinition {
                            predicates: vec![ResolutionPredicate::SurfaceIs(
                                super::TargetSurface::Http,
                            )],
                            action: ResolutionAction::ResolveToChannel { channel_id },
                        },
                    },
                )
                .await
                .expect("local policy rule");
        }
        service
            .set_channel_active(tenant_id, inactive_id, false)
            .await
            .expect("make first target unavailable");

        let decision = ChannelResolver::new(db)
            .resolve(&RequestFacts {
                tenant_id,
                header_channel_id: Some(inactive_id),
                header_channel_slug: Some("inactive".into()),
                query_channel_slug: Some("inactive".into()),
                ..Default::default()
            })
            .await
            .expect("continue past unavailable selectors");
        assert_eq!(decision.source, Some(ChannelResolutionOrigin::Policy));
        assert_eq!(
            decision.detail.expect("active policy target").channel.id,
            active_id
        );
        for stage in [
            ResolutionStage::HeaderId,
            ResolutionStage::HeaderSlug,
            ResolutionStage::Query,
            ResolutionStage::Policy,
        ] {
            assert!(
                decision
                    .trace
                    .iter()
                    .any(|step| step.stage == stage && step.outcome == ResolutionOutcome::Rejected)
            );
        }
    }

    #[tokio::test]
    async fn resolver_prefers_explicit_selectors_before_host_and_default() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;

        let default_channel_id = create_channel(&db, tenant_id, "default").await;
        let header_channel_id = create_channel(&db, tenant_id, "header").await;
        let host_channel_id = create_channel(&db, tenant_id, "host").await;
        add_web_target(&db, host_channel_id, "shop.example.test").await;

        let resolver = ChannelResolver::new(db);
        let decision = resolver
            .resolve(&RequestFacts {
                tenant_id,
                header_channel_id: Some(header_channel_id),
                header_channel_slug: Some("missing".to_string()),
                query_channel_slug: Some("missing-query".to_string()),
                host: Some("shop.example.test".to_string()),
                ..RequestFacts::default()
            })
            .await
            .expect("resolution should succeed");

        assert_eq!(decision.source, Some(ChannelResolutionOrigin::HeaderId));
        assert_eq!(
            decision.detail.expect("detail").channel.id,
            header_channel_id
        );
        assert_ne!(header_channel_id, default_channel_id);
    }

    #[tokio::test]
    async fn resolver_returns_trace_for_unresolved_request() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;

        let resolver = ChannelResolver::new(db);
        let decision = resolver
            .resolve(&RequestFacts {
                tenant_id,
                host: Some("bad host".to_string()),
                ..RequestFacts::default()
            })
            .await
            .expect("resolution should succeed");

        assert!(decision.detail.is_none(), "request should stay unresolved");
        assert!(
            decision.source.is_none(),
            "unresolved request has no source"
        );
        assert!(
            decision
                .trace
                .iter()
                .any(|step| step.outcome == ResolutionOutcome::Rejected),
            "trace must explain rejected invalid host"
        );
    }

    #[tokio::test]
    async fn resolver_stops_at_host_before_policy_stage() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;

        let channel_id = create_channel(&db, tenant_id, "host").await;
        add_web_target(&db, channel_id, "shop.example.test").await;

        let resolver = ChannelResolver::new(db);
        let decision = resolver
            .resolve(&RequestFacts {
                tenant_id,
                host: Some("shop.example.test".to_string()),
                ..RequestFacts::default()
            })
            .await
            .expect("resolution should succeed");

        assert_eq!(decision.source, Some(ChannelResolutionOrigin::Host));
        assert!(
            !decision
                .trace
                .iter()
                .any(|step| step.stage == super::ResolutionStage::Policy),
            "policy stage must not run after a built-in host match"
        );
    }

    #[tokio::test]
    async fn resolver_uses_policy_after_host_miss_and_before_default() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;

        let default_channel_id = create_channel(&db, tenant_id, "default").await;
        let policy_channel_id = create_channel(&db, tenant_id, "policy").await;
        add_policy_rule(
            &db,
            tenant_id,
            policy_channel_id,
            vec![
                ResolutionPredicate::SurfaceIs(super::TargetSurface::Http),
                ResolutionPredicate::LocaleEquals("ru-by".to_string()),
            ],
        )
        .await;

        let resolver = ChannelResolver::new(db);
        let decision = resolver
            .resolve(&RequestFacts {
                tenant_id,
                locale: Some("RU_BY".to_string()),
                ..RequestFacts::default()
            })
            .await
            .expect("resolution should succeed");

        assert_eq!(decision.source, Some(ChannelResolutionOrigin::Policy));
        assert_eq!(
            decision.detail.expect("detail").channel.id,
            policy_channel_id
        );
        assert_ne!(policy_channel_id, default_channel_id);
    }

    #[tokio::test]
    async fn unsupported_policy_schema_cannot_be_evaluated_edited_or_activated() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let default_id = create_channel(&db, tenant_id, "default").await;
        let target_id = create_channel(&db, tenant_id, "policy").await;
        add_policy_rule(
            &db,
            tenant_id,
            target_id,
            vec![ResolutionPredicate::LocaleEquals("en".into())],
        )
        .await;
        let service = selected_channel_service(db.clone());
        let rule = service
            .list_active_resolution_rules(tenant_id)
            .await
            .unwrap()
            .remove(0);
        let replacement = service
            .create_resolution_policy_set(CreateChannelResolutionPolicySetInput {
                tenant_id,
                slug: "replacement".into(),
                name: "Replacement".into(),
                is_active: false,
            })
            .await
            .unwrap();

        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE channel_resolution_policy_sets SET schema_version = 2 WHERE id = ?",
            [rule.policy_set_id.into()],
        ))
        .await
        .unwrap();
        let facts = RequestFacts {
            tenant_id,
            locale: Some("en".into()),
            ..Default::default()
        };
        let resolver = ChannelResolver::new(db);
        assert!(matches!(
            resolver.resolve(&facts).await,
            Err(crate::ChannelError::Database(_))
        ));
        assert!(matches!(
            service
                .create_resolution_rule(
                    rule.policy_set_id,
                    CreateChannelResolutionRuleInput {
                        priority: 20,
                        is_active: true,
                        definition: rule.definition.clone(),
                    },
                )
                .await,
            Err(crate::ChannelError::InvalidPolicyOperation(_))
        ));

        service
            .set_active_resolution_policy_set(replacement.id)
            .await
            .unwrap();
        assert!(matches!(
            service
                .set_active_resolution_policy_set(rule.policy_set_id)
                .await,
            Err(crate::ChannelError::InvalidPolicyOperation(_))
        ));
        let decision = resolver.resolve(&facts).await.unwrap();
        assert_eq!(decision.source, Some(ChannelResolutionOrigin::Default));
        assert_eq!(decision.detail.unwrap().channel.id, default_id);
    }

    #[tokio::test]
    async fn inconsistent_stored_action_is_rejected_until_explicitly_repaired() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let default_channel_id = create_channel(&db, tenant_id, "default").await;
        let policy_channel_id = create_channel(&db, tenant_id, "policy").await;
        let other_channel_id = create_channel(&db, tenant_id, "other").await;
        add_policy_rule(
            &db,
            tenant_id,
            policy_channel_id,
            vec![ResolutionPredicate::LocaleEquals("en".into())],
        )
        .await;

        let definition = ChannelResolutionRuleDefinition {
            predicates: vec![ResolutionPredicate::LocaleEquals("en".into())],
            action: ResolutionAction::ResolveToChannel {
                channel_id: other_channel_id,
            },
        };
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE channel_resolution_policy_rules SET definition = ? WHERE action_channel_id = ?",
            [
                serde_json::to_string(&definition).unwrap().into(),
                policy_channel_id.into(),
            ],
        ))
        .await
        .unwrap();

        let facts = RequestFacts {
            tenant_id,
            locale: Some("en".into()),
            ..Default::default()
        };
        let resolver = ChannelResolver::new(db.clone());
        let decision = resolver.resolve(&facts).await.unwrap();
        assert_eq!(decision.source, Some(ChannelResolutionOrigin::Default));
        assert_eq!(decision.detail.unwrap().channel.id, default_channel_id);
        assert!(decision.trace.iter().any(|step| {
            step.stage == ResolutionStage::Policy
                && step.outcome == ResolutionOutcome::Rejected
                && step.detail.contains("inconsistent action channel")
        }));

        let service = selected_channel_service(db);
        let rule = service
            .list_active_resolution_rules(tenant_id)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(rule.action_channel_id, policy_channel_id);
        let mut patch = crate::UpdateChannelResolutionRuleInput {
            priority: None,
            is_active: None,
            action_channel_id: None,
            host_equals: None,
            host_suffix: None,
            oauth_app_id: None,
            surface: None,
            locale: Some(crate::ChannelRuleFieldEdit::new("en".into(), "fr".into())),
        };
        assert!(matches!(
            service
                .update_resolution_rule(rule.policy_set_id, rule.id, patch.clone())
                .await,
            Err(crate::ChannelError::InvalidPolicyOperation(_))
        ));
        patch.locale = None;
        patch.is_active = Some(crate::ChannelRuleFieldEdit::new(true, false));
        service
            .update_resolution_rule(rule.policy_set_id, rule.id, patch.clone())
            .await
            .unwrap();
        patch.is_active = Some(crate::ChannelRuleFieldEdit::new(false, true));
        assert!(matches!(
            service
                .update_resolution_rule(rule.policy_set_id, rule.id, patch.clone())
                .await,
            Err(crate::ChannelError::InvalidPolicyOperation(_))
        ));
        patch.action_channel_id = Some(crate::ChannelRuleFieldEdit::new(
            policy_channel_id,
            other_channel_id,
        ));
        let repaired = service
            .update_resolution_rule(rule.policy_set_id, rule.id, patch)
            .await
            .unwrap();
        assert_eq!(repaired.action_channel_id, other_channel_id);
        assert_eq!(repaired.definition.action_channel_id(), other_channel_id);
        let decision = resolver.resolve(&facts).await.unwrap();
        assert_eq!(decision.source, Some(ChannelResolutionOrigin::Policy));
        assert_eq!(decision.detail.unwrap().channel.id, other_channel_id);
    }

    #[tokio::test]
    async fn invalid_stored_locale_rule_is_rejected_and_can_be_repaired() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;
        let default_channel_id = create_channel(&db, tenant_id, "default").await;
        let policy_channel_id = create_channel(&db, tenant_id, "policy").await;
        add_policy_rule(
            &db,
            tenant_id,
            policy_channel_id,
            vec![ResolutionPredicate::LocaleEquals("en".to_string())],
        )
        .await;

        // Simulate a definition accepted by the former locale parser.
        let definition = ChannelResolutionRuleDefinition {
            predicates: vec![ResolutionPredicate::LocaleEquals(" UND ".to_string())],
            action: ResolutionAction::ResolveToChannel {
                channel_id: policy_channel_id,
            },
        };
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE channel_resolution_policy_rules SET definition = ? WHERE action_channel_id = ?",
            [
                serde_json::to_string(&definition).unwrap().into(),
                policy_channel_id.into(),
            ],
        ))
        .await
        .expect("legacy definition should be stored");

        let facts = RequestFacts {
            tenant_id,
            locale: Some("en".to_string()),
            ..Default::default()
        };
        let resolver = ChannelResolver::new(db.clone());
        let decision = resolver
            .resolve(&facts)
            .await
            .expect("fallback remains available");
        assert_eq!(decision.source, Some(ChannelResolutionOrigin::Default));
        assert_eq!(decision.detail.unwrap().channel.id, default_channel_id);
        assert!(decision.trace.iter().any(|step| {
            step.stage == ResolutionStage::Policy
                && step.outcome == ResolutionOutcome::Rejected
                && step.detail.contains("invalid runtime locale")
        }));

        let service = selected_channel_service(db);
        let rule = service
            .list_active_resolution_rules(tenant_id)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(rule.definition, definition);
        let toggle = |expected, value| crate::UpdateChannelResolutionRuleInput {
            priority: None,
            is_active: Some(crate::ChannelRuleFieldEdit::new(expected, value)),
            action_channel_id: None,
            host_equals: None,
            host_suffix: None,
            oauth_app_id: None,
            surface: None,
            locale: None,
        };
        service
            .update_resolution_rule(rule.policy_set_id, rule.id, toggle(true, false))
            .await
            .unwrap();
        assert!(matches!(
            service
                .update_resolution_rule(rule.policy_set_id, rule.id, toggle(false, true))
                .await,
            Err(crate::ChannelError::InvalidPolicyDefinition(_))
        ));
        // Both REST and the native admin adapter use this DTO conversion.
        let repair = |expected: &str| {
            crate::update_resolution_rule_input(crate::UpdateResolutionRuleRequest {
                priority: None,
                is_active: Some(crate::ChannelRuleFieldEdit::new(false, true)),
                action_channel_id: None,
                host_equals: None,
                host_suffix: None,
                oauth_app_id: None,
                surface: None,
                locale: Some(crate::ChannelRuleFieldEdit::new(
                    expected.into(),
                    " EN ".into(),
                )),
            })
        };
        assert!(matches!(
            service
                .update_resolution_rule(rule.policy_set_id, rule.id, repair("und"))
                .await,
            Err(crate::ChannelError::Conflict(_))
        ));
        service
            .update_resolution_rule(rule.policy_set_id, rule.id, repair(" UND "))
            .await
            .expect("the operator can repair the invalid predicate");
        let decision = resolver
            .resolve(&facts)
            .await
            .expect("repaired rule resolves");
        assert_eq!(decision.source, Some(ChannelResolutionOrigin::Policy));
        assert_eq!(decision.detail.unwrap().channel.id, policy_channel_id);
    }

    #[tokio::test]
    async fn resolver_falls_back_to_default_after_policy_miss() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant").await;

        let default_channel_id = create_channel(&db, tenant_id, "default").await;
        let policy_channel_id = create_channel(&db, tenant_id, "policy").await;
        add_policy_rule(
            &db,
            tenant_id,
            policy_channel_id,
            vec![ResolutionPredicate::LocaleEquals("ru-by".to_string())],
        )
        .await;

        let resolver = ChannelResolver::new(db);
        let decision = resolver
            .resolve(&RequestFacts {
                tenant_id,
                locale: Some("en-us".to_string()),
                ..RequestFacts::default()
            })
            .await
            .expect("resolution should succeed");

        assert_eq!(decision.source, Some(ChannelResolutionOrigin::Default));
        assert_eq!(
            decision.detail.expect("detail").channel.id,
            default_channel_id
        );
        assert!(
            decision
                .trace
                .iter()
                .any(|step| step.stage == super::ResolutionStage::Policy),
            "policy stage should be visible before default fallback"
        );
    }
}
