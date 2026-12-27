//! Typed streaming transport for the separately deployed sandbox worker.

mod client;
#[cfg(test)]
mod contract_tests;
mod server;
#[cfg(test)]
mod tests;

pub mod proto {
    tonic::include_proto!("rustok.sandbox");
}

pub use client::GrpcRhaiExecutor;
pub use server::{SandboxWorkerGrpcService, SandboxWorkerReadiness};
pub use tonic::transport::ClientTlsConfig;

/// Deployment identity evidence one worker reports about itself.
///
/// Every digest is a canonical `sha256:<hex>` string computed or validated
/// by the worker process from its own deployment facts (its binary, its
/// admitted image digest, its isolation envelope). Hosts use this as the
/// isolated-pool input to the governed runtime fingerprint and must fail
/// closed when the worker cannot supply it.
pub use proto::WorkerIdentity as SandboxWorkerIdentity;

impl SandboxWorkerIdentity {
    fn validate(&self) -> Result<(), String> {
        let canonical_digest = |value: &str| {
            value.strip_prefix("sha256:").is_some_and(|hex| {
                hex.len() == 64
                    && hex
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
        };
        if ![
            &self.executor_binary_digest,
            &self.engine_build_digest,
            &self.worker_image_digest,
            &self.engine_config_digest,
        ]
        .into_iter()
        .all(|digest| canonical_digest(digest))
            || self.target_cpu_contract.trim().is_empty()
            || self.target_cpu_contract.chars().any(char::is_control)
            || self.runtime_abi != rustok_sandbox::RHAI_SANDBOX_RUNTIME_ABI
            || !matches!(self.isolation_runtime.as_str(), "gvisor" | "kata")
        {
            return Err("sandbox worker did not supply valid deployment identity evidence".into());
        }
        Ok(())
    }
}

/// Exact revision of the independently deployed worker wire contract.
pub const SANDBOX_WORKER_PROTOCOL_REVISION: u32 = 2;

/// Covers the admitted 64 MiB artifact payload plus bounded framing overhead.
/// The shared mTLS foundation also enforces its absolute 128 MiB ceiling.
pub const SANDBOX_WORKER_MAX_MESSAGE_SIZE: usize = 72 * 1024 * 1024;
