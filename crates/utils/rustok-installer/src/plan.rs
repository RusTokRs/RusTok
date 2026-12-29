use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::InstancePlacement;
use crate::secrets::{SecretMode, SecretValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallEnvironment {
    Local,
    Demo,
    Test,
    Production,
}

impl InstallEnvironment {
    pub fn is_production(self) -> bool {
        matches!(self, Self::Production)
    }

    pub fn parse_cli_value(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "local" => Ok(Self::Local),
            "demo" => Ok(Self::Demo),
            "test" => Ok(Self::Test),
            "production" | "prod" => Ok(Self::Production),
            _ => Err(format!("unknown install environment `{value}`")),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Demo => "demo",
            Self::Test => "test",
            Self::Production => "production",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallProfile {
    DevLocal,
    Monolith,
    HybridAdmin,
    HeadlessLeptos,
}

impl InstallProfile {
    pub fn parse_cli_value(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "dev_local" | "dev-local" | "dev" => Ok(Self::DevLocal),
            "monolith" => Ok(Self::Monolith),
            "hybrid_admin" | "hybrid-admin" => Ok(Self::HybridAdmin),
            "headless_leptos" | "headless-leptos" => Ok(Self::HeadlessLeptos),
            _ => Err(format!("unknown install profile `{value}`")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseEngine {
    Postgres,
    Sqlite,
}

impl DatabaseEngine {
    pub fn parse_cli_value(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "postgres" | "postgresql" => Ok(Self::Postgres),
            "sqlite" => Ok(Self::Sqlite),
            _ => Err(format!("unknown database engine `{value}`")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub engine: DatabaseEngine,
    pub url: SecretValue,
    #[serde(default)]
    pub create_if_missing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantBootstrap {
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminBootstrap {
    pub email: String,
    pub password: SecretValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeedProfile {
    None,
    Minimal,
    Dev,
}

impl SeedProfile {
    /// Parses the stable CLI/environment representation of a seed profile.
    pub fn parse_cli_value(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" => Ok(Self::None),
            "minimal" => Ok(Self::Minimal),
            "dev" => Ok(Self::Dev),
            _ => Err(format!("unknown seed profile `{value}`")),
        }
    }

    /// Legacy development seed requests sample content for the verified
    /// enabled owners; it never selects modules. New installs use the
    /// independent InstallPlan demo intent.
    pub const fn imports_demo_data(self) -> bool {
        matches!(self, Self::Dev)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ModuleSelection {
    #[serde(default)]
    pub enable: Vec<String>,
    #[serde(default)]
    pub disable: Vec<String>,
}

impl ModuleSelection {
    /// Bind the plan's module choices to the host's admitted inventory before
    /// any installer mutation. Runtime-core modules cannot be disabled.
    pub fn validate_admitted(
        &self,
        contains: impl Fn(&str) -> bool,
        protected: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        for slug in self.enable.iter().chain(&self.disable) {
            if slug.is_empty() || !seen.insert(slug.as_str()) {
                return Err(format!(
                    "Duplicate, empty or contradictory module selection: {slug}"
                ));
            }
            if !contains(slug) {
                return Err(format!("Module {slug} is not in the admitted native build"));
            }
        }
        for slug in &self.disable {
            if protected(slug) {
                return Err(format!("Module {slug} cannot be disabled"));
            }
        }
        Ok(())
    }
}

/// Immutable selected-distribution identity bound by a trusted executable host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallComposition {
    pub revision: String,
    pub hash: String,
}

/// Exact immutable distribution bundle selected by a trusted release owner.
///
#[cfg(not(feature = "host-runtime"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallDistributionRole {
    Monolith,
    Api,
    AdminSsr,
    StorefrontSsr,
    Worker,
    Registry,
}

#[cfg(not(feature = "host-runtime"))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallDistributionRoleArtifact {
    pub role: InstallDistributionRole,
    pub artifact_digest: String,
}

/// This identity is deliberately separate from [`InstallComposition`]. The
/// composition proves that the executable host understands the selected
/// module graph; this binding identifies the admitted bytes that deployment
/// agents must materialize and observe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallDistributionBinding {
    pub preparation_id: Uuid,
    pub distribution_release_id: Uuid,
    pub bundle_reference: String,
    pub bundle_root_digest: String,
    pub role_set_digest: String,
    #[cfg(feature = "host-runtime")]
    pub roles: Vec<rustok_modules::ModuleStaticDistributionRoleArtifact>,
    #[cfg(not(feature = "host-runtime"))]
    pub roles: Vec<InstallDistributionRoleArtifact>,
    /// Present only for a fresh target whose trusted host verified the signed
    /// base receipt before the owner schema existed. Owner-ledger resolution
    /// leaves this empty.
    #[cfg(feature = "host-runtime")]
    pub bootstrap_receipt: Option<Box<rustok_modules::ModuleStaticDistributionBootstrapReceipt>>,
    #[cfg(not(feature = "host-runtime"))]
    pub bootstrap_receipt: Option<Box<serde_json::Value>>,
}

impl InstallDistributionBinding {
    pub fn validate(&self) -> Result<(), String> {
        if self.preparation_id.is_nil() {
            return Err("distribution preparation ID must not be nil".to_string());
        }
        if self.distribution_release_id.is_nil() {
            return Err("distribution release ID must not be nil".to_string());
        }
        for (label, digest) in [
            ("bundle root", &self.bundle_root_digest),
            ("role set", &self.role_set_digest),
        ] {
            if !valid_sha256_digest(digest) {
                return Err(format!(
                    "distribution {label} digest must use canonical sha256:<lowercase-hex> form"
                ));
            }
        }
        if self.bundle_reference.trim().is_empty()
            || self.bundle_reference.len() > 512
            || !self
                .bundle_reference
                .ends_with(&format!("@{}", self.bundle_root_digest))
        {
            return Err(
                "distribution bundle reference must be digest-pinned to its exact root".to_string(),
            );
        }
        #[cfg(feature = "host-runtime")]
        if self.bootstrap_receipt.as_ref().is_some_and(|receipt| {
            receipt.payload.preparation_id != self.preparation_id
                || receipt.payload.distribution_release_id != self.distribution_release_id
                || receipt.payload.preparation.evidence.bundle_reference != self.bundle_reference
                || receipt.payload.preparation.evidence.bundle_root_digest
                    != self.bundle_root_digest
                || receipt.payload.preparation.evidence.role_set_digest != self.role_set_digest
                || receipt.payload.preparation.evidence.roles != self.roles
        }) {
            return Err(
                "distribution binding does not match its signed bootstrap receipt".to_string(),
            );
        }
        #[cfg(feature = "host-runtime")]
        if self.roles.is_empty()
            || rustok_modules::ModuleStaticDistributionBuildEvidence::role_set_digest(&self.roles)
                .map_err(|_| "distribution role artifacts are invalid".to_string())?
                != self.role_set_digest
        {
            return Err("distribution role artifacts do not match the role-set digest".to_string());
        }
        #[cfg(not(feature = "host-runtime"))]
        if self.roles.is_empty() {
            return Err("distribution role artifacts must not be empty".to_string());
        }
        Ok(())
    }

    /// Check the sole owner's import acknowledgement against the exact
    /// signed plan. A missing receipt is normal only for an already
    /// admitted owner-ledger release.
    #[cfg(feature = "host-runtime")]
    pub fn validate_bootstrap_import(
        &self,
        imported: Option<&rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
    ) -> Result<(), String> {
        self.validate()?;
        match (self.bootstrap_receipt.as_deref(), imported) {
            (None, None) => Ok(()),
            (None, Some(_)) => {
                Err("unexpected base-distribution import for an already admitted plan".into())
            }
            (Some(_), None) => Err("signed base distribution has no import acknowledgement".into()),
            (Some(receipt), Some(imported)) => {
                let digest = receipt
                    .digest()
                    .map_err(|_| "signed base-distribution receipt digest is invalid")?;
                if imported.preparation_id != self.preparation_id
                    || imported.distribution_release_id != self.distribution_release_id
                    || imported.release_revision != 1
                    || imported.receipt_digest != digest
                {
                    return Err("base-distribution import acknowledgement differs from the exact signed plan".into());
                }
                Ok(())
            }
        }
    }

    /// Shape-check the descriptive binding returned by the live owner.
    /// This does not replace the owner's signature and database verification.
    #[cfg(feature = "host-runtime")]
    pub fn validate_bootstrap_readback(
        &self,
        current: Option<&rustok_modules::ModuleStaticDistributionInstallBinding>,
    ) -> Result<(), String> {
        self.validate()?;
        match (self.bootstrap_receipt.as_deref(), current) {
            (None, None) => Ok(()),
            (Some(_), Some(binding))
                if binding.preparation_id == self.preparation_id
                    && binding.distribution_release_id == self.distribution_release_id
                    && binding.bundle_reference == self.bundle_reference
                    && binding.bundle_root_digest == self.bundle_root_digest
                    && binding.role_set_digest == self.role_set_digest
                    && binding.roles == self.roles =>
            {
                Ok(())
            }
            _ => Err("current owner binding differs from the signed install plan".into()),
        }
    }
}

/// Requested Events delivery for an installation, not the authoritative
/// persisted runtime profile. Iggy currently requires a pre-admitted target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallEventDelivery {
    #[default]
    Outbox,
    Iggy,
}

impl InstallEventDelivery {
    pub fn parse_cli_value(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "outbox" => Ok(Self::Outbox),
            "iggy" => Ok(Self::Iggy),
            _ => Err(format!(
                "unknown installer event delivery profile `{value}`"
            )),
        }
    }
}

/// Deployment topology selected for one installation plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallTopology {
    pub schema_version: u8,
    pub mode: InstallTopologyMode,
    /// An omitted choice is the standard Outbox installation, never Iggy
    /// inferred from a database or deployment environment.
    #[serde(default)]
    pub event_delivery: InstallEventDelivery,
    /// A wizard may submit an unbound topology shape. CLI and HTTP hosts bind
    /// this field from their selected distribution before preflight or apply.
    pub composition: Option<InstallComposition>,
    /// Trusted owner binding for one already admitted role bundle. Transport
    /// clients may not choose this value; the local host replaces or clears it
    /// before preflight.
    pub distribution: Option<InstallDistributionBinding>,
    pub surfaces: Vec<InstallSurface>,
    pub roles: Vec<InstallRoleAssignment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallTopologyMode {
    Monolith,
    Distributed,
}

impl InstallTopologyMode {
    pub fn parse_cli_value(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "monolith" => Ok(Self::Monolith),
            "distributed" => Ok(Self::Distributed),
            _ => Err(format!("unknown install topology `{value}`")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallRole {
    Monolith,
    Api,
    AdminSsr,
    StorefrontSsr,
    Worker,
    Registry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallSurface {
    Api,
    Admin,
    Storefront,
    Worker,
    Registry,
}

impl InstallSurface {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Admin => "admin",
            Self::Storefront => "storefront",
            Self::Worker => "worker",
            Self::Registry => "registry",
        }
    }
}

impl InstallRole {
    /// Returns whether a process role may own a selected runtime surface.
    ///
    /// A monolith intentionally owns every selected surface. Distributed roles
    /// are single-purpose so an adapter cannot silently deploy an API-capable
    /// process in place of a worker, registry, or SSR surface.
    pub fn supports_surface(self, surface: InstallSurface) -> bool {
        match self {
            Self::Monolith => true,
            Self::Api => surface == InstallSurface::Api,
            Self::AdminSsr => surface == InstallSurface::Admin,
            Self::StorefrontSsr => surface == InstallSurface::Storefront,
            Self::Worker => surface == InstallSurface::Worker,
            Self::Registry => surface == InstallSurface::Registry,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Monolith => "monolith",
            Self::Api => "api",
            Self::AdminSsr => "admin_ssr",
            Self::StorefrontSsr => "storefront_ssr",
            Self::Worker => "worker",
            Self::Registry => "registry",
        }
    }

    #[cfg(feature = "host-runtime")]
    pub const fn static_distribution_role(self) -> rustok_modules::ModuleStaticDistributionRole {
        match self {
            Self::Monolith => rustok_modules::ModuleStaticDistributionRole::Monolith,
            Self::Api => rustok_modules::ModuleStaticDistributionRole::Api,
            Self::AdminSsr => rustok_modules::ModuleStaticDistributionRole::AdminSsr,
            Self::StorefrontSsr => rustok_modules::ModuleStaticDistributionRole::StorefrontSsr,
            Self::Worker => rustok_modules::ModuleStaticDistributionRole::Worker,
            Self::Registry => rustok_modules::ModuleStaticDistributionRole::Registry,
        }
    }

    #[cfg(not(feature = "host-runtime"))]
    pub const fn static_distribution_role(self) -> InstallDistributionRole {
        match self {
            Self::Monolith => InstallDistributionRole::Monolith,
            Self::Api => InstallDistributionRole::Api,
            Self::AdminSsr => InstallDistributionRole::AdminSsr,
            Self::StorefrontSsr => InstallDistributionRole::StorefrontSsr,
            Self::Worker => InstallDistributionRole::Worker,
            Self::Registry => InstallDistributionRole::Registry,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRoleAssignment {
    pub role: InstallRole,
    pub surfaces: Vec<InstallSurface>,
}

impl InstallTopology {
    pub fn for_mode(mode: InstallTopologyMode) -> Self {
        let surfaces = vec![
            InstallSurface::Api,
            InstallSurface::Admin,
            InstallSurface::Storefront,
            InstallSurface::Worker,
        ];
        let roles = match mode {
            InstallTopologyMode::Monolith => vec![InstallRoleAssignment {
                role: InstallRole::Monolith,
                surfaces: surfaces.clone(),
            }],
            InstallTopologyMode::Distributed => vec![
                InstallRoleAssignment {
                    role: InstallRole::Api,
                    surfaces: vec![InstallSurface::Api],
                },
                InstallRoleAssignment {
                    role: InstallRole::AdminSsr,
                    surfaces: vec![InstallSurface::Admin],
                },
                InstallRoleAssignment {
                    role: InstallRole::StorefrontSsr,
                    surfaces: vec![InstallSurface::Storefront],
                },
                InstallRoleAssignment {
                    role: InstallRole::Worker,
                    surfaces: vec![InstallSurface::Worker],
                },
            ],
        };
        Self {
            schema_version: 1,
            mode,
            event_delivery: InstallEventDelivery::Outbox,
            composition: None,
            distribution: None,
            surfaces,
            roles,
        }
    }

    pub fn with_event_delivery(mut self, profile: InstallEventDelivery) -> Self {
        self.event_delivery = profile;
        self
    }

    pub fn bind_composition(mut self, revision: String, hash: String) -> Self {
        self.composition = Some(InstallComposition { revision, hash });
        self
    }

    pub fn bind_distribution(mut self, distribution: InstallDistributionBinding) -> Self {
        self.distribution = Some(distribution);
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err(format!(
                "unsupported install topology schema version `{}`",
                self.schema_version
            ));
        }
        let composition = self.composition.as_ref().ok_or_else(|| {
            "install topology is not bound to a distribution composition".to_string()
        })?;
        if composition.revision.trim().is_empty() {
            return Err("install topology composition revision is required".to_string());
        }
        if composition.hash.len() != 64
            || !composition
                .hash
                .chars()
                .all(|value| value.is_ascii_hexdigit())
        {
            return Err(
                "install topology composition hash must be a SHA-256 hex value".to_string(),
            );
        }
        if let Some(distribution) = &self.distribution {
            distribution.validate()?;
            #[cfg(feature = "host-runtime")]
            if let Some(receipt) = &distribution.bootstrap_receipt
                && (receipt.payload.host_composition_revision != composition.revision
                    || receipt.payload.host_composition_hash != composition.hash)
            {
                return Err(
                    "signed bootstrap receipt composition does not match the installer host"
                        .to_string(),
                );
            }
        } else {
            return Err(
                "install topology is not bound to an admitted distribution bundle".to_string(),
            );
        }
        let mut selected_surfaces = std::collections::BTreeSet::new();
        for surface in &self.surfaces {
            if !selected_surfaces.insert(*surface as u8) {
                return Err("install topology selects a surface more than once".to_string());
            }
        }
        if selected_surfaces.is_empty() {
            return Err("install topology must select at least one surface".to_string());
        }
        let mut assigned_roles = std::collections::BTreeSet::new();
        let mut assigned_surfaces = std::collections::BTreeSet::new();
        for assignment in &self.roles {
            if !assigned_roles.insert(assignment.role as u8) {
                return Err("install topology assigns a role more than once".to_string());
            }
            if self.mode == InstallTopologyMode::Monolith
                && assignment.role != InstallRole::Monolith
            {
                return Err("monolith topology may only use the monolith role".to_string());
            }
            if self.mode == InstallTopologyMode::Distributed
                && assignment.role == InstallRole::Monolith
            {
                return Err("distributed topology may not use the monolith role".to_string());
            }
            if assignment.surfaces.is_empty() {
                return Err(
                    "install topology role assignment must own at least one surface".to_string(),
                );
            }
            for surface in &assignment.surfaces {
                let key = *surface as u8;
                if !selected_surfaces.contains(&key) || !assigned_surfaces.insert(key) {
                    return Err("install topology assigns a surface more than once or outside its selection".to_string());
                }
                if !assignment.role.supports_surface(*surface) {
                    return Err(format!(
                        "install role `{}` may not own surface `{}`",
                        assignment.role.as_str(),
                        surface.as_str(),
                    ));
                }
            }
        }
        if self.mode == InstallTopologyMode::Monolith && self.roles.len() != 1 {
            return Err("monolith topology requires exactly one role".to_string());
        }
        if self.mode == InstallTopologyMode::Distributed && self.roles.len() < 2 {
            return Err("distributed topology requires at least two roles".to_string());
        }
        if assigned_surfaces != selected_surfaces {
            return Err(
                "install topology leaves a selected surface without exactly one owner".to_string(),
            );
        }
        let Some(distribution) = self.distribution.as_ref() else {
            return Err("install topology leaves a distribution binding unassigned".to_string());
        };
        let distribution_roles = distribution
            .roles
            .iter()
            .map(|artifact| artifact.role)
            .collect::<std::collections::HashSet<_>>();
        let topology_roles = self
            .roles
            .iter()
            .map(|assignment| assignment.role.static_distribution_role())
            .collect::<std::collections::HashSet<_>>();
        if !topology_roles.is_subset(&distribution_roles) {
            return Err(
                "install topology requests a role absent from the admitted distribution bundle"
                    .to_string(),
            );
        }
        Ok(())
    }
}

fn valid_sha256_digest(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .chars()
            .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallPlan {
    pub placement: InstancePlacement,
    pub environment: InstallEnvironment,
    pub profile: InstallProfile,
    pub database: DatabaseConfig,
    pub tenant: TenantBootstrap,
    pub admin: AdminBootstrap,
    pub modules: ModuleSelection,
    pub topology: InstallTopology,
    pub seed_profile: SeedProfile,
    /// Explicit owner-content import, independent of environment, module
    /// selection and legacy development seed principals.
    #[serde(default, skip_serializing_if = "is_false")]
    pub import_demo_data: bool,
    pub secrets_mode: SecretMode,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl InstallPlan {
    /// Preserve legacy Dev requests, but never require Dev for safe,
    /// explicit sample-content import in a production deployment.
    pub const fn requests_demo_data(&self) -> bool {
        self.import_demo_data || self.seed_profile.imports_demo_data()
    }

    pub fn production_minimal(
        placement: InstancePlacement,
        database_url: SecretValue,
        tenant: TenantBootstrap,
        admin: AdminBootstrap,
        composition: InstallComposition,
        distribution: InstallDistributionBinding,
    ) -> Self {
        Self {
            placement,
            environment: InstallEnvironment::Production,
            profile: InstallProfile::Monolith,
            database: DatabaseConfig {
                engine: DatabaseEngine::Postgres,
                url: database_url,
                create_if_missing: false,
            },
            tenant,
            admin,
            modules: ModuleSelection::default(),
            topology: InstallTopology::for_mode(InstallTopologyMode::Monolith)
                .bind_composition(composition.revision, composition.hash)
                .bind_distribution(distribution),
            seed_profile: SeedProfile::Minimal,
            import_demo_data: false,
            secrets_mode: SecretMode::ExternalSecret,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DatabaseEngine, InstallEnvironment, InstallProfile, SeedProfile};
    #[cfg(feature = "host-runtime")]
    use super::{
        InstallDistributionBinding, InstallRole, InstallSurface, InstallTopology,
        InstallTopologyMode,
    };

    #[test]
    fn admitted_module_selection_rejects_unavailable_duplicate_and_core_disables() {
        use super::ModuleSelection;
        let validate = |selection: ModuleSelection| {
            selection.validate_admitted(
                |slug| ["auth", "pages"].contains(&slug),
                |slug| slug == "auth",
            )
        };
        assert!(
            validate(ModuleSelection {
                enable: vec!["pages".into()],
                disable: vec![]
            })
            .is_ok()
        );
        assert!(
            validate(ModuleSelection {
                enable: vec!["forum".into()],
                disable: vec![]
            })
            .is_err()
        );
        assert!(
            validate(ModuleSelection {
                enable: vec!["pages".into()],
                disable: vec!["pages".into()]
            })
            .is_err()
        );
        assert!(
            validate(ModuleSelection {
                enable: vec![],
                disable: vec!["auth".into()]
            })
            .is_err()
        );
    }

    #[test]
    fn demo_seed_intent_is_independent_of_module_selection() {
        assert!(SeedProfile::Dev.imports_demo_data());
        assert!(!SeedProfile::Minimal.imports_demo_data());
        assert!(!SeedProfile::None.imports_demo_data());
    }

    #[test]
    fn seed_profile_parsing_is_normalized_and_rejects_unknown_values() {
        assert_eq!(SeedProfile::parse_cli_value(" DEV "), Ok(SeedProfile::Dev));
        assert_eq!(
            SeedProfile::parse_cli_value("unknown").unwrap_err(),
            "unknown seed profile `unknown`"
        );
    }

    #[test]
    fn installation_contract_parsers_accept_documented_aliases() {
        assert_eq!(
            InstallEnvironment::parse_cli_value("prod"),
            Ok(InstallEnvironment::Production)
        );
        assert!(InstallProfile::parse_cli_value("headless-next").is_err());
        assert_eq!(
            DatabaseEngine::parse_cli_value("postgresql"),
            Ok(DatabaseEngine::Postgres)
        );
    }

    #[cfg(feature = "host-runtime")]
    #[test]
    fn topology_requires_bound_composition_and_exact_surface_ownership() {
        let unbound = InstallTopology::for_mode(InstallTopologyMode::Monolith);
        assert!(unbound.validate().is_err());

        let distributed = InstallTopology::for_mode(InstallTopologyMode::Distributed)
            .bind_composition("distribution@1".to_string(), "a".repeat(64))
            .bind_distribution(distributed_distribution());
        assert!(distributed.validate().is_ok());

        let missing_bundle = InstallTopology::for_mode(InstallTopologyMode::Distributed)
            .bind_composition("distribution@1".to_string(), "a".repeat(64));
        assert_eq!(
            missing_bundle.validate().unwrap_err(),
            "install topology is not bound to an admitted distribution bundle"
        );

        let monolith_with_bundle = InstallTopology::for_mode(InstallTopologyMode::Monolith)
            .bind_composition("distribution@1".to_string(), "a".repeat(64))
            .bind_distribution(distribution());
        assert!(monolith_with_bundle.validate().is_ok());
    }

    #[cfg(feature = "host-runtime")]
    #[test]
    fn distributed_topology_rejects_a_role_owning_another_roles_surface() {
        let mut topology = InstallTopology::for_mode(InstallTopologyMode::Distributed)
            .bind_composition("distribution@1".to_string(), "a".repeat(64))
            .bind_distribution(distributed_distribution());
        let api = topology
            .roles
            .iter_mut()
            .find(|assignment| assignment.role == InstallRole::Api)
            .unwrap();
        api.surfaces = vec![InstallSurface::Worker];

        assert_eq!(
            topology.validate().unwrap_err(),
            "install role `api` may not own surface `worker`"
        );
    }

    #[cfg(feature = "host-runtime")]
    #[test]
    fn distribution_binding_rejects_missing_authority_and_noncanonical_digests() {
        let mut binding = distribution();
        binding.preparation_id = uuid::Uuid::nil();
        assert_eq!(
            binding.validate().unwrap_err(),
            "distribution preparation ID must not be nil"
        );

        let mut binding = distribution();
        binding.bundle_root_digest = format!("sha256:{}", "A".repeat(64));
        assert_eq!(
            binding.validate().unwrap_err(),
            "distribution bundle root digest must use canonical sha256:<lowercase-hex> form"
        );

        let mut binding = distribution();
        binding.roles[0].artifact_digest = format!("sha256:{}", "e".repeat(64));
        assert_eq!(
            binding.validate().unwrap_err(),
            "distribution role artifacts do not match the role-set digest"
        );
    }

    #[cfg(feature = "host-runtime")]
    #[test]
    fn one_universal_bundle_supports_monolith_or_distributed_assignments() {
        let mut monolith = InstallTopology::for_mode(InstallTopologyMode::Monolith)
            .bind_composition("distribution@1".to_string(), "a".repeat(64));
        monolith.distribution = Some(universal_distribution());
        monolith.validate().unwrap();

        let mut distributed = InstallTopology::for_mode(InstallTopologyMode::Distributed)
            .bind_composition("distribution@1".to_string(), "a".repeat(64));
        distributed.distribution = Some(universal_distribution());
        distributed.validate().unwrap();
    }

    #[cfg(feature = "host-runtime")]
    fn universal_distribution() -> InstallDistributionBinding {
        let roles = [
            rustok_modules::ModuleStaticDistributionRole::Monolith,
            rustok_modules::ModuleStaticDistributionRole::Api,
            rustok_modules::ModuleStaticDistributionRole::AdminSsr,
            rustok_modules::ModuleStaticDistributionRole::StorefrontSsr,
            rustok_modules::ModuleStaticDistributionRole::Worker,
            rustok_modules::ModuleStaticDistributionRole::Registry,
        ]
        .into_iter()
        .map(
            |role| rustok_modules::ModuleStaticDistributionRoleArtifact {
                role,
                artifact_digest: format!("sha256:{}", "d".repeat(64)),
            },
        )
        .collect::<Vec<_>>();
        InstallDistributionBinding {
            preparation_id: uuid::Uuid::from_u128(1),
            distribution_release_id: uuid::Uuid::from_u128(2),
            bundle_reference: format!("registry.example/rustok/base@sha256:{}", "b".repeat(64)),
            bundle_root_digest: format!("sha256:{}", "b".repeat(64)),
            role_set_digest:
                rustok_modules::ModuleStaticDistributionBuildEvidence::role_set_digest(&roles)
                    .unwrap(),
            roles,
            bootstrap_receipt: None,
        }
    }

    #[cfg(feature = "host-runtime")]
    fn distribution() -> InstallDistributionBinding {
        let roles = vec![rustok_modules::ModuleStaticDistributionRoleArtifact {
            role: rustok_modules::ModuleStaticDistributionRole::Monolith,
            artifact_digest: format!("sha256:{}", "d".repeat(64)),
        }];
        InstallDistributionBinding {
            preparation_id: uuid::Uuid::from_u128(1),
            distribution_release_id: uuid::Uuid::from_u128(2),
            bundle_reference: format!("registry.example/rustok/base@sha256:{}", "b".repeat(64)),
            bundle_root_digest: format!("sha256:{}", "b".repeat(64)),
            role_set_digest:
                rustok_modules::ModuleStaticDistributionBuildEvidence::role_set_digest(&roles)
                    .unwrap(),
            roles,
            bootstrap_receipt: None,
        }
    }

    #[cfg(feature = "host-runtime")]
    fn distributed_distribution() -> InstallDistributionBinding {
        let roles = [
            rustok_modules::ModuleStaticDistributionRole::Api,
            rustok_modules::ModuleStaticDistributionRole::AdminSsr,
            rustok_modules::ModuleStaticDistributionRole::StorefrontSsr,
            rustok_modules::ModuleStaticDistributionRole::Worker,
        ]
        .into_iter()
        .enumerate()
        .map(
            |(index, role)| rustok_modules::ModuleStaticDistributionRoleArtifact {
                role,
                artifact_digest: format!("sha256:{:064x}", index + 1),
            },
        )
        .collect::<Vec<_>>();
        InstallDistributionBinding {
            preparation_id: uuid::Uuid::from_u128(1),
            distribution_release_id: uuid::Uuid::from_u128(2),
            bundle_reference: format!("registry.example/rustok/base@sha256:{}", "b".repeat(64)),
            bundle_root_digest: format!("sha256:{}", "b".repeat(64)),
            role_set_digest:
                rustok_modules::ModuleStaticDistributionBuildEvidence::role_set_digest(&roles)
                    .unwrap(),
            roles,
            bootstrap_receipt: None,
        }
    }
}
