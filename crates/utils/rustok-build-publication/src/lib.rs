//! # RusToK Build Publication
//!
//! Shared secret-minimizing publication adapters for isolated build workers.

mod credentials;
mod publication;
mod signing;
mod signing_environment;

pub use credentials::{
    CommandRegistryCredentialBroker, PullRegistryCredentialLease, RegistryCredentialBroker,
    RegistryCredentialError, RegistryCredentialLease, validate_fixed_program,
};
pub use publication::{
    SignedOciArtifactPublicationError, SignedOciArtifactPublicationReceipt,
    publish_signed_oci_artifact,
};
pub use signing::{
    CosignArtifactSigner, CosignAttestationPredicate, CosignSigningError, CosignSigningMode,
};
pub use signing_environment::CosignSigningEnvironment;

#[cfg(test)]
mod contract_tests;
