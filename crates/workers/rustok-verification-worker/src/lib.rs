#![doc = include_str!("../CRATE_API.md")]

pub mod cosign;
mod cosign_environment;
pub mod native_signature;
pub mod policy;
pub mod service;

#[cfg(test)]
mod contract_tests;

pub use cosign::CosignTrustVerifier;
pub use cosign_environment::CosignExecutionEnvironment;
pub use native_signature::{CosignNativeServerSignatureVerifier, NativeServerSignaturePolicy};
pub use policy::{
    TrustRepository, VerificationPolicy, VerificationRetiringTrustRoot, VerificationTrustRoot,
    VerificationTrustRoots,
};
pub use rustok_verification_transport::VerificationGrpcService;
pub use rustok_worker_transport::MutualTlsListenerConfig;
pub use service::{VerificationRouter, VerificationWorker, VerificationWorkerError};
