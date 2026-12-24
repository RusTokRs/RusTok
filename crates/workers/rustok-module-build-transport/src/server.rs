use std::sync::Arc;

use rustok_modules::{
    ModuleBuildExecutionFence, ModuleBuildProtocolError, ModuleBuildRequest, ModuleBuildResult,
    ModuleBuildWorker, ModuleBuildWorkerReadiness,
};
use rustok_worker_transport::WorkerAdmission;
use tonic::{Request, Response, Status};

use crate::module_build_proto::module_build_service_server::ModuleBuildService;
use crate::module_build_proto::{
    ExecuteBuildRequest, ExecuteBuildResponse, ReadinessRequest, ReadinessResponse,
};

/// Worker-side gRPC adapter. The deployment supplies the isolated executor;
/// this transport maps only the Rust-owned request/result protocol to mTLS RPC.
pub struct ModuleBuildGrpcService<W> {
    worker: Arc<W>,
    admission: WorkerAdmission,
}

impl<W> std::fmt::Debug for ModuleBuildGrpcService<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleBuildGrpcService")
            .finish_non_exhaustive()
    }
}

impl<W> ModuleBuildGrpcService<W> {
    pub fn new(worker: Arc<W>, admission: WorkerAdmission) -> Self {
        Self { worker, admission }
    }
}

#[tonic::async_trait]
impl<W> ModuleBuildService for ModuleBuildGrpcService<W>
where
    W: ModuleBuildWorker + ModuleBuildWorkerReadiness + 'static,
{
    async fn get_readiness(
        &self,
        _request: Request<ReadinessRequest>,
    ) -> Result<Response<ReadinessResponse>, Status> {
        Ok(Response::new(ReadinessResponse {
            ready: self.worker.is_ready(),
        }))
    }

    async fn execute_claimed_build(
        &self,
        request: Request<ExecuteBuildRequest>,
    ) -> Result<Response<ExecuteBuildResponse>, Status> {
        let _permit = self.admission.acquire().await?;
        let (request, fence) = decode_request(request.into_inner())?;
        let result = self
            .worker
            .execute_build(request, fence.clone())
            .await
            .map_err(worker_status)?;
        encode_result(result, &fence)
    }

    async fn recover_completed(
        &self,
        request: Request<ExecuteBuildRequest>,
    ) -> Result<Response<ExecuteBuildResponse>, Status> {
        let _permit = self.admission.acquire().await?;
        let (request, fence) = decode_request(request.into_inner())?;
        let result = self
            .worker
            .recover_completed(request, fence.clone())
            .await
            .map_err(worker_status)?;
        encode_result(result, &fence)
    }
}

fn decode_request(
    request: ExecuteBuildRequest,
) -> Result<(ModuleBuildRequest, ModuleBuildExecutionFence), Status> {
    let build: ModuleBuildRequest = serde_json::from_slice(&request.module_build_request_json)
        .map_err(|_| Status::invalid_argument("invalid module build request framing"))?;
    let fence: ModuleBuildExecutionFence = serde_json::from_slice(&request.execution_fence_json)
        .map_err(|_| Status::invalid_argument("invalid module build fence framing"))?;
    build.validate().map_err(worker_status)?;
    fence.validate_against(&build).map_err(worker_status)?;
    Ok((build, fence))
}

fn encode_result(
    result: ModuleBuildResult,
    fence: &ModuleBuildExecutionFence,
) -> Result<Response<ExecuteBuildResponse>, Status> {
    let payload = serde_json::to_vec(&result)
        .map_err(|_| Status::internal("could not encode module build result"))?;
    Ok(Response::new(ExecuteBuildResponse {
        module_build_result_json: payload,
        execution_fence_json: serde_json::to_vec(fence)
            .map_err(|_| Status::internal("could not encode module build fence"))?,
    }))
}

pub(crate) fn worker_status(error: ModuleBuildProtocolError) -> Status {
    match error {
        ModuleBuildProtocolError::InvalidRequest
        | ModuleBuildProtocolError::InvalidDigest
        | ModuleBuildProtocolError::InvalidReference
        | ModuleBuildProtocolError::InvalidDependencyPolicy
        | ModuleBuildProtocolError::InvalidLimits
        | ModuleBuildProtocolError::InvalidNetworkPolicy
        | ModuleBuildProtocolError::InvalidValidationProfiles => {
            Status::invalid_argument("module build request rejected")
        }
        ModuleBuildProtocolError::ReconciliationRequired => {
            Status::aborted("module build outcome requires reconciliation")
        }
        ModuleBuildProtocolError::InvalidResult => {
            Status::failed_precondition("module build result inconsistent")
        }
        _ => Status::unavailable("module build worker unavailable"),
    }
}
