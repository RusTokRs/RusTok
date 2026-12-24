use async_trait::async_trait;
use rustok_modules::{
    ModuleBuildExecutionFence, ModuleBuildProtocolError, ModuleBuildRequest, ModuleBuildResult,
    ModuleBuildWorker,
};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use tonic::{Code, Request, Status};

use crate::module_build_proto::module_build_service_client::ModuleBuildServiceClient;
use crate::module_build_proto::{ExecuteBuildRequest, ExecuteBuildResponse, ReadinessRequest};

/// Owner-side adapter for the separately deployed build worker. Connection,
/// deadline, protocol, and worker errors are returned to the caller; this
/// adapter never falls back to in-process Cargo execution.
pub struct GrpcModuleBuildWorker {
    client: ModuleBuildServiceClient<Channel>,
}

impl std::fmt::Debug for GrpcModuleBuildWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrpcModuleBuildWorker")
            .finish_non_exhaustive()
    }
}

impl GrpcModuleBuildWorker {
    fn from_channel(channel: Channel) -> Self {
        Self {
            client: ModuleBuildServiceClient::new(channel),
        }
    }

    /// Connects with deployment-provided mTLS identity, trust root, and worker
    /// domain. This is the only connection constructor.
    pub async fn connect_with_tls(
        endpoint: Endpoint,
        tls_config: ClientTlsConfig,
    ) -> Result<Self, String> {
        let channel = endpoint
            .tls_config(tls_config)
            .map_err(|error| error.to_string())?
            .connect()
            .await
            .map_err(|error| error.to_string())?;
        Ok(Self::from_channel(channel))
    }

    /// Probes the authenticated worker listener after startup validation.
    pub async fn check_readiness(&self) -> Result<(), String> {
        let response = self
            .client
            .clone()
            .get_readiness(Request::new(ReadinessRequest {}))
            .await
            .map_err(|error| error.to_string())?
            .into_inner();
        if response.ready {
            Ok(())
        } else {
            Err("module build worker reported not ready".to_string())
        }
    }
}

#[async_trait]
impl ModuleBuildWorker for GrpcModuleBuildWorker {
    async fn execute_build(
        &self,
        request: ModuleBuildRequest,
        fence: ModuleBuildExecutionFence,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
        let payload = encode_request(&request, &fence)?;
        let response = self
            .client
            .clone()
            .execute_claimed_build(Request::new(payload))
            .await
            .map_err(decode_status)?
            .into_inner();
        decode_result(response, &request, &fence)
    }

    async fn recover_completed(
        &self,
        request: ModuleBuildRequest,
        fence: ModuleBuildExecutionFence,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
        let payload = encode_request(&request, &fence)?;
        let response = self
            .client
            .clone()
            .recover_completed(Request::new(payload))
            .await
            .map_err(decode_status)?
            .into_inner();
        decode_result(response, &request, &fence)
    }
}

fn encode_request(
    request: &ModuleBuildRequest,
    fence: &ModuleBuildExecutionFence,
) -> Result<ExecuteBuildRequest, ModuleBuildProtocolError> {
    request.validate()?;
    fence.validate_against(request)?;
    let payload =
        serde_json::to_vec(request).map_err(|_| ModuleBuildProtocolError::InvalidRequest)?;
    let execution_fence_json =
        serde_json::to_vec(fence).map_err(|_| ModuleBuildProtocolError::InvalidRequest)?;
    Ok(ExecuteBuildRequest {
        module_build_request_json: payload,
        execution_fence_json,
    })
}

fn decode_result(
    response: ExecuteBuildResponse,
    request: &ModuleBuildRequest,
    expected_fence: &ModuleBuildExecutionFence,
) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
    validate_returned_fence(&response.execution_fence_json, expected_fence)?;
    let result: ModuleBuildResult = serde_json::from_slice(&response.module_build_result_json)
        .map_err(|_| ModuleBuildProtocolError::InvalidResult)?;
    result.validate_against(request)?;
    if matches!(
        result.outcome,
        rustok_modules::ModuleBuildOutcome::Succeeded
    ) && result.publication.is_none()
    {
        return Err(ModuleBuildProtocolError::InvalidResult);
    }
    Ok(result)
}

pub(crate) fn validate_returned_fence(
    bytes: &[u8],
    expected_fence: &ModuleBuildExecutionFence,
) -> Result<(), ModuleBuildProtocolError> {
    let returned: ModuleBuildExecutionFence =
        serde_json::from_slice(bytes).map_err(|_| ModuleBuildProtocolError::InvalidResult)?;
    if &returned != expected_fence {
        return Err(ModuleBuildProtocolError::InvalidResult);
    }
    Ok(())
}

pub(crate) fn decode_status(status: Status) -> ModuleBuildProtocolError {
    match status.code() {
        Code::InvalidArgument => ModuleBuildProtocolError::InvalidRequest,
        Code::FailedPrecondition => ModuleBuildProtocolError::InvalidResult,
        Code::Aborted => ModuleBuildProtocolError::ReconciliationRequired,
        _ => ModuleBuildProtocolError::Transport("module build worker unavailable".into()),
    }
}
