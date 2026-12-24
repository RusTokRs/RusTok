//! Bounded diagnostic exit codes for the managed Core executable.
//!
//! These describe the last entered host startup phase, not an admission or
//! readiness receipt. No database URL, filesystem path, configuration value
//! or underlying error is carried across the process boundary.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ManagedCoreStartupStage {
    Telemetry = 19,
    Configuration = 20,
    EndpointConfiguration = 21,
    SignedPreparation = 22,
    SecurityBootstrap = 23,
    IndependentAuthority = 24,
    DatabaseBinding = 25,
    WorkerAdmission = 26,
    SchemaReadiness = 27,
    JwtLease = 28,
    RuntimeContext = 29,
    RuntimeOwners = 30,
    ApplicationRouter = 31,
    Listener = 32,
    Serving = 33,
}

impl ManagedCoreStartupStage {
    const ALL: [Self; 15] = [
        Self::Telemetry,
        Self::Configuration,
        Self::EndpointConfiguration,
        Self::SignedPreparation,
        Self::SecurityBootstrap,
        Self::IndependentAuthority,
        Self::DatabaseBinding,
        Self::WorkerAdmission,
        Self::SchemaReadiness,
        Self::JwtLease,
        Self::RuntimeContext,
        Self::RuntimeOwners,
        Self::ApplicationRouter,
        Self::Listener,
        Self::Serving,
    ];

    pub const fn exit_code(self) -> u8 {
        self as u8
    }

    pub fn from_exit_code(code: i32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|stage| i32::from(stage.exit_code()) == code)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Telemetry => "telemetry",
            Self::Configuration => "configuration",
            Self::EndpointConfiguration => "endpoint_configuration",
            Self::SignedPreparation => "signed_preparation",
            Self::SecurityBootstrap => "security_bootstrap",
            Self::IndependentAuthority => "independent_authority",
            Self::DatabaseBinding => "database_binding",
            Self::WorkerAdmission => "worker_admission",
            Self::SchemaReadiness => "schema_readiness",
            Self::JwtLease => "jwt_lease",
            Self::RuntimeContext => "runtime_context",
            Self::RuntimeOwners => "runtime_owners",
            Self::ApplicationRouter => "application_router",
            Self::Listener => "listener",
            Self::Serving => "serving",
        }
    }
}

impl fmt::Display for ManagedCoreStartupStage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label())
    }
}

/// Deliberately discards the potentially sensitive underlying host error.
#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
#[error("managed Core host failed at stage {stage}")]
pub struct ManagedCoreStartupFailure {
    pub stage: ManagedCoreStartupStage,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn managed_core_startup_stage_codes_are_unique_bounded_and_reversible() {
        let mut codes = BTreeSet::new();
        for stage in ManagedCoreStartupStage::ALL {
            assert!(codes.insert(stage.exit_code()));
            assert!((19..=33).contains(&stage.exit_code()));
            assert_eq!(
                ManagedCoreStartupStage::from_exit_code(i32::from(stage.exit_code())),
                Some(stage)
            );
            assert!(
                stage
                    .label()
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            );
        }
        for code in [-1, 0, 1, 18, 34, 137, 255] {
            assert_eq!(ManagedCoreStartupStage::from_exit_code(code), None);
        }
    }
}
