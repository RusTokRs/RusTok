//! Typed gRPC adapter for the `rustok-modules` trust-verification port.

pub mod artifact_pull;
pub mod client;
pub mod server;

#[cfg(test)]
mod contract_tests;

pub mod proto {
    tonic::include_proto!("rustok.verification.v1");
}

pub use artifact_pull::{
    ArtifactPullGrpcService, ArtifactPullPeerPolicy, ArtifactPullRepository, GrpcArtifactRegistry,
};
pub use client::GrpcTrustVerifier;
pub use server::VerificationGrpcService;
pub use tonic::transport::ClientTlsConfig;
