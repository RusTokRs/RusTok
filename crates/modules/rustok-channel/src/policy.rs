use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ChannelTargetType;
use crate::error::{ChannelError, ChannelResult};
use crate::resolution::{RequestFacts, TargetSurface};

pub const CHANNEL_RESOLUTION_POLICY_SCHEMA_VERSION: i32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "value")]
pub enum ResolutionPredicate {
    HostEquals(String),
    HostSuffix(String),
    OAuthAppEquals(Uuid),
    SurfaceIs(TargetSurface),
    LocaleEquals(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum ResolutionAction {
    ResolveToChannel { channel_id: Uuid },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelResolutionRuleDefinition {
    pub predicates: Vec<ResolutionPredicate>,
    pub action: ResolutionAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredChannelResolutionRule {
    pub id: Uuid,
    pub policy_set_id: Uuid,
    pub policy_set_slug: String,
    pub priority: i32,
    pub action_channel_id: Uuid,
    pub definition: ChannelResolutionRuleDefinition,
}

impl ChannelResolutionRuleDefinition {
    pub fn validated(self) -> ChannelResult<Self> {
        self.validate(false)
    }

    /// Keep previously stored invalid locale predicates visible for repair.
    /// They never match runtime facts, and new definitions remain strict.
    pub(crate) fn validated_for_read(self) -> ChannelResult<Self> {
        self.validate(true)
    }

    fn validate(self, allow_invalid_locale: bool) -> ChannelResult<Self> {
        if self.predicates.is_empty() {
            return Err(ChannelError::InvalidPolicyDefinition(
                "resolution rule must contain at least one predicate".to_string(),
            ));
        }

        match self.action {
            ResolutionAction::ResolveToChannel { channel_id } if channel_id.is_nil() => {
                return Err(ChannelError::InvalidPolicyDefinition(
                    "resolve_to_channel action requires a non-nil channel_id".to_string(),
                ));
            }
            _ => {}
        }

        let predicates = self
            .predicates
            .into_iter()
            .map(|predicate| {
                if allow_invalid_locale && predicate.has_invalid_runtime_locale() {
                    Ok(predicate)
                } else {
                    predicate.validated()
                }
            })
            .collect::<ChannelResult<Vec<_>>>()?;

        // A rule is a conjunction: reject duplicate kinds and host predicates
        // that cannot match the same host.
        let mut host_equals = None;
        let mut host_suffix = None;
        let mut seen_oauth_app = false;
        let mut seen_surface = false;
        let mut seen_locale = false;
        for predicate in &predicates {
            let already_seen = match predicate {
                ResolutionPredicate::HostEquals(host) => {
                    host_equals.replace(host.as_str()).is_some()
                }
                ResolutionPredicate::HostSuffix(suffix) => {
                    host_suffix.replace(suffix.as_str()).is_some()
                }
                ResolutionPredicate::OAuthAppEquals(_) => {
                    std::mem::replace(&mut seen_oauth_app, true)
                }
                ResolutionPredicate::SurfaceIs(_) => std::mem::replace(&mut seen_surface, true),
                ResolutionPredicate::LocaleEquals(_) => std::mem::replace(&mut seen_locale, true),
            };
            if already_seen {
                return Err(ChannelError::InvalidPolicyDefinition(format!(
                    "resolution rule repeats the `{}` predicate; combine it into a single predicate instead",
                    predicate.kind()
                )));
            }
        }
        if let (Some(host), Some(suffix)) = (host_equals, host_suffix)
            && !host_matches_suffix(host, suffix)
        {
            return Err(ChannelError::InvalidPolicyDefinition(
                "resolution rule's `host_equals` must match its `host_suffix`".to_string(),
            ));
        }

        Ok(Self {
            predicates,
            action: self.action,
        })
    }

    pub(crate) fn has_invalid_runtime_locale(&self) -> bool {
        self.predicates
            .iter()
            .any(ResolutionPredicate::has_invalid_runtime_locale)
    }

    pub fn matches(&self, facts: &RequestFacts) -> bool {
        self.predicates
            .iter()
            .all(|predicate| predicate.matches(facts))
    }

    pub fn action_channel_id(&self) -> Uuid {
        match self.action {
            ResolutionAction::ResolveToChannel { channel_id } => channel_id,
        }
    }
}

impl ResolutionPredicate {
    /// Stable predicate discriminator used in validation diagnostics.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::HostEquals(_) => "host_equals",
            Self::HostSuffix(_) => "host_suffix",
            Self::OAuthAppEquals(_) => "oauth_app_equals",
            Self::SurfaceIs(_) => "surface_is",
            Self::LocaleEquals(_) => "locale_equals",
        }
    }

    fn has_invalid_runtime_locale(&self) -> bool {
        matches!(self, Self::LocaleEquals(value) if normalize_locale(value).is_err())
    }

    fn validated(self) -> ChannelResult<Self> {
        match self {
            Self::HostEquals(value) => Ok(Self::HostEquals(normalize_host_predicate(
                &value,
                "host_equals",
            )?)),
            Self::HostSuffix(value) => Ok(Self::HostSuffix(normalize_host_predicate(
                &value,
                "host_suffix",
            )?)),
            Self::OAuthAppEquals(app_id) => {
                if app_id.is_nil() {
                    return Err(ChannelError::InvalidPolicyDefinition(
                        "oauth_app_equals requires a non-nil app_id".to_string(),
                    ));
                }
                Ok(Self::OAuthAppEquals(app_id))
            }
            Self::SurfaceIs(surface) => Ok(Self::SurfaceIs(surface)),
            Self::LocaleEquals(locale) => Ok(Self::LocaleEquals(normalize_locale(&locale)?)),
        }
    }

    fn matches(&self, facts: &RequestFacts) -> bool {
        match self {
            Self::HostEquals(expected) => normalized_request_host(facts)
                .as_deref()
                .is_some_and(|host| host == expected),
            Self::HostSuffix(expected_suffix) => normalized_request_host(facts)
                .as_deref()
                .is_some_and(|host| host_matches_suffix(host, expected_suffix)),
            Self::OAuthAppEquals(app_id) => facts.oauth_app_id == Some(*app_id),
            Self::SurfaceIs(surface) => &facts.surface == surface,
            Self::LocaleEquals(expected) => {
                normalize_locale(expected).ok().is_some_and(|expected| {
                    facts
                        .locale
                        .as_deref()
                        .and_then(|value| normalize_locale(value).ok())
                        .is_some_and(|locale| locale == expected)
                })
            }
        }
    }
}

// Match the suffix itself or a strict subdomain, never a partial label.
fn host_matches_suffix(host: &str, suffix: &str) -> bool {
    host == suffix
        || host
            .strip_suffix(suffix)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn normalize_host_predicate(raw: &str, predicate_name: &str) -> ChannelResult<String> {
    ChannelTargetType::WebDomain
        .normalize_value(raw)
        .ok_or_else(|| {
            ChannelError::InvalidPolicyDefinition(format!(
                "{predicate_name} requires a canonical web_domain-like host value"
            ))
        })
}

fn normalized_request_host(facts: &RequestFacts) -> Option<String> {
    facts
        .host
        .as_deref()
        .and_then(|value| ChannelTargetType::WebDomain.normalize_value(value))
}

/// Use the platform's runtime locale identity, preserving the existing
/// lowercase policy wire representation for already-stored rules and edits.
fn normalize_locale(raw: &str) -> ChannelResult<String> {
    rustok_api::RuntimeLocale::new(raw)
        .map(|locale| locale.as_str().to_ascii_lowercase())
        .map_err(|error| ChannelError::InvalidPolicyDefinition(format!("locale_equals: {error}")))
}

#[cfg(test)]
mod tests {
    use super::{
        ChannelResolutionRuleDefinition, ResolutionAction, ResolutionPredicate,
        StoredChannelResolutionRule,
    };
    use crate::resolution::{RequestFacts, TargetSurface};
    use uuid::Uuid;

    #[test]
    fn exact_host_and_suffix_must_agree_on_domain_labels() {
        let channel_id = Uuid::new_v4();
        for (host, valid) in [
            ("example.test", true),
            ("shop.example.test", true),
            ("badexample.test", false),
            ("example.test.invalid", false),
        ] {
            let definition = ChannelResolutionRuleDefinition {
                predicates: vec![
                    ResolutionPredicate::HostEquals(host.to_string()),
                    ResolutionPredicate::HostSuffix("example.test".to_string()),
                ],
                action: ResolutionAction::ResolveToChannel { channel_id },
            };
            let result = definition.validated();
            assert_eq!(result.is_ok(), valid, "{host}");
            if let Ok(rule) = result {
                assert!(rule.matches(&RequestFacts {
                    host: Some(host.to_string()),
                    ..Default::default()
                }));
            }
        }
    }

    #[test]
    fn validates_and_normalizes_host_and_locale_predicates() {
        let channel_id = Uuid::new_v4();
        let definition = ChannelResolutionRuleDefinition {
            predicates: vec![
                ResolutionPredicate::HostEquals(" HTTPS://Shop.Example.TEST:443/ ".to_string()),
                ResolutionPredicate::LocaleEquals(" RU_by ".to_string()),
            ],
            action: ResolutionAction::ResolveToChannel { channel_id },
        }
        .validated()
        .expect("definition should be valid");

        assert_eq!(
            definition.predicates,
            vec![
                ResolutionPredicate::HostEquals("shop.example.test".to_string()),
                ResolutionPredicate::LocaleEquals("ru-by".to_string()),
            ]
        );
        assert_eq!(definition.action_channel_id(), channel_id);
    }

    #[test]
    fn locale_predicates_follow_runtime_locale_identity() {
        for (configured, request, expected) in [
            ("zh_Hant_TW", "zh-Hant-TW", "zh-hant-tw"),
            ("iw-IL", "he-IL", "he-il"),
            ("es-419", "es-419", "es-419"),
        ] {
            let rule = ChannelResolutionRuleDefinition {
                predicates: vec![ResolutionPredicate::LocaleEquals(configured.to_string())],
                action: ResolutionAction::ResolveToChannel {
                    channel_id: Uuid::new_v4(),
                },
            }
            .validated()
            .expect("valid runtime locale");
            assert_eq!(
                rule.predicates,
                vec![ResolutionPredicate::LocaleEquals(expected.to_string())]
            );
            assert!(rule.matches(&RequestFacts {
                locale: Some(request.to_string()),
                ..Default::default()
            }));
            assert!(!rule.matches(&RequestFacts {
                locale: Some("und".to_string()),
                ..Default::default()
            }));
            assert!(!rule.matches(&RequestFacts::default()));
        }
        assert!(
            ResolutionPredicate::LocaleEquals("und".to_string())
                .validated()
                .is_err()
        );
    }

    #[test]
    fn host_suffix_matches_only_canonical_subdomains() {
        let rule = StoredChannelResolutionRule {
            id: Uuid::new_v4(),
            policy_set_id: Uuid::new_v4(),
            policy_set_slug: "default".to_string(),
            priority: 10,
            action_channel_id: Uuid::new_v4(),
            definition: ChannelResolutionRuleDefinition {
                predicates: vec![
                    ResolutionPredicate::SurfaceIs(TargetSurface::Http),
                    ResolutionPredicate::HostSuffix("example.test".to_string()),
                ],
                action: ResolutionAction::ResolveToChannel {
                    channel_id: Uuid::new_v4(),
                },
            }
            .validated()
            .expect("definition should be valid"),
        };

        assert!(rule.definition.matches(&RequestFacts {
            tenant_id: Uuid::new_v4(),
            surface: TargetSurface::Http,
            host: Some("shop.example.test".to_string()),
            ..RequestFacts::default()
        }));
        assert!(!rule.definition.matches(&RequestFacts {
            tenant_id: Uuid::new_v4(),
            surface: TargetSurface::Http,
            host: Some("badexample.test".to_string()),
            ..RequestFacts::default()
        }));
    }

    #[test]
    fn rejects_nil_channel_id_in_action() {
        let error = ChannelResolutionRuleDefinition {
            predicates: vec![ResolutionPredicate::SurfaceIs(TargetSurface::Http)],
            action: ResolutionAction::ResolveToChannel {
                channel_id: Uuid::nil(),
            },
        }
        .validated()
        .unwrap_err();

        assert!(error.to_string().contains("non-nil channel_id"));
    }

    #[test]
    fn rejects_nil_oauth_app_id_in_predicate() {
        let error = ChannelResolutionRuleDefinition {
            predicates: vec![ResolutionPredicate::OAuthAppEquals(Uuid::nil())],
            action: ResolutionAction::ResolveToChannel {
                channel_id: Uuid::new_v4(),
            },
        }
        .validated()
        .unwrap_err();

        assert!(error.to_string().contains("non-nil app_id"));
    }
}
