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

#[derive(Clone, Debug, Deserialize)]
pub struct RootTenantPage {
    pub root_tenant_id: uuid::Uuid,
    pub active_profile: RootRuntimeProfile,
    pub routing_domain_required: bool,
    pub tenants: Vec<RootTenant>,
    pub total: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RootTenant {
    pub id: uuid::Uuid,
    pub slug: String,
    pub name: String,
    pub domain: Option<String>,
    pub is_active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootRuntimeProfile {
    SingleTenant,
    MultiTenant,
    Development,
}

#[derive(Clone, Serialize)]
pub struct CreateTenant {
    pub name: String,
    pub slug: String,
    pub domain: Option<String>,
    pub admin: InitialAdmin,
}

#[derive(Clone, Serialize)]
pub struct InitialAdmin {
    pub name: String,
    pub email: String,
    pub password: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct NativeAssignment {
    pub grant: NativeGrant,
    pub tenant_enabled: Option<bool>,
    pub default_enabled: bool,
    pub effective: rustok_api::ModuleEffectivePolicyDecisionView,
}

#[derive(Clone, Debug, Deserialize)]
pub struct NativeGrant {
    pub module_slug: String,
    pub allowed: bool,
    pub revision: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ChangeGrant {
    pub allowed: bool,
    pub expected_revision: u64,
    pub idempotency_key: uuid::Uuid,
}
