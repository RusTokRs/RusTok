//! Isolated process boundary for module-build execution.

pub mod artifact;
pub mod materializer;
mod offline_cache;
mod output;
pub mod policy;
mod process;
pub mod runner;
pub mod source;
mod sparse_index;
mod tool;

#[cfg(test)]
mod contract_tests;

pub use artifact::{
    ArtifactDescriptorError, ArtifactDescriptorFinalizer, BuildEvidenceError,
    BuildEvidenceInspector, ComponentArtifactError, ComponentArtifactInspector,
    FinalizedDescriptor, PublicationBundleCollector, PublicationBundleError, WitContractError,
    WitContractInspector,
};
pub use materializer::{DependencyMaterializationError, OciScopedDependencyMaterializer};
pub use output::{OutputDirectory, OutputError};
pub use policy::{
    CargoMetadataError, CargoMetadataInspector, SourcePolicyError, SourcePolicyPreflight,
};
pub use runner::{OciJobBuildWorker, OciJobRuntime};
pub use source::{SourceMaterializationError, SourceMaterializer};
