//! Trusted process boundary for native static-distribution CI execution.

#[cfg(test)]
#[path = "tests/native_release_fixture.rs"]
mod native_release_fixture;

mod executor;
mod fixed_process;
mod job;
mod publisher;

#[cfg(test)]
mod contract_tests;

pub use executor::{
    StaticDistributionJobReceipt, StaticDistributionJobRequest, StaticDistributionWorker,
};
pub use job::{
    NativeAdminToolchain, NativeCandidateServerArtifact, NativeIggyBrokerArtifact,
    NativeIggyBrokerInput, NativeReleaseHandoffRequest, NativeReleaseTestObservation,
    NativeRemoteLauncherConfig, NativeRemoteReleaseHandoffRequest, NativeServerHandoff,
    NativeServerHandoffError, NativeServerHandoffReceipt, NativeServerHandoffRequest,
    PreparedNativeCandidateWorkspace, PreparedStaticDistributionWorkspace,
    StaticDistributionJobConfig, StaticDistributionJobError, StaticDistributionJobPaths,
    StaticDistributionPublicationReceipt, StaticDistributionPublisherRequest,
    StaticDistributionTestEvidence, compile_native_candidate_descriptor,
    compile_native_candidate_server, materialize_native_candidate_descriptor,
    materialize_native_candidate_workspace, materialize_static_distribution_workspace,
    qualify_native_release_descriptor_tests, qualify_native_release_tests,
    run_native_remote_launcher, run_static_distribution_job,
};
pub use publisher::{
    SignedNativeServerArtifact, StaticDistributionPublisherConfig,
    StaticDistributionPublisherError, StaticDistributionPublisherPaths,
    run_static_distribution_publisher,
};
