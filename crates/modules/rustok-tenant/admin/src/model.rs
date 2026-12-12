use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenantAdminBootstrap {
    pub tenant: TenantAdminTenant,
    pub modules: Option<Vec<TenantAdminModule>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenantAdminTenant {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub domain: Option<String>,
    pub is_active: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenantAdminModule {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub kind: String,
    pub enabled: bool,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteLanguage {
    pub locale: String,
    pub name: String,
    pub native_name: String,
    pub is_default: bool,
    pub is_enabled: bool,
    pub fallback_locale: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteLanguageScope {
    pub tenant_id: uuid::Uuid,
    pub actor_id: uuid::Uuid,
    pub session_id: uuid::Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteLanguagePolicy {
    pub scope: SiteLanguageScope,
    pub revision: i64,
    pub can_manage: bool,
    pub languages: Vec<SiteLanguage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaceSiteLanguagesInput {
    pub scope: SiteLanguageScope,
    pub expected_revision: i64,
    pub idempotency_key: uuid::Uuid,
    pub languages: Vec<SiteLanguage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SiteLanguageSaveOutcome {
    Saved,
    Rejected(String),
}
