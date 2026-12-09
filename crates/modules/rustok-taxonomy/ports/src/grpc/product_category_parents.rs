#[cfg(feature = "grpc-client")]
use std::collections::BTreeMap;

use rustok_api::{PortContext, PortError};
use uuid::Uuid;

use super::{MAX_CONTEXT_FIELD_BYTES, proto::ReadProductCategoryParentsRequest, timeout};
use crate::{ProductCategoryParentsReadPort, validate_product_category_parent_ids};

const MAX_REQUEST: usize = 192 * 1024;
const MAX_RESPONSE: usize = 512 * 1024;

fn validate_context(wire: &ReadProductCategoryParentsRequest) -> Result<(), PortError> {
    if [
        Some(wire.correlation_id.as_str()),
        wire.traceparent.as_deref(),
        wire.causation_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|field| field.len() > MAX_CONTEXT_FIELD_BYTES)
    {
        return Err(PortError::validation(
            "taxonomy.product_category_context_invalid",
            "Taxonomy hierarchy context is invalid",
        ));
    }
    Ok(())
}

fn uuid(bytes: &[u8]) -> Option<Uuid> {
    Uuid::from_slice(bytes).ok().filter(|id| !id.is_nil())
}

#[cfg(feature = "grpc-client")]
mod client {
    use super::*;
    use crate::authorize_product_category_parents_read;
    use crate::grpc::{
        AUTHORIZATION, authorization, client::connection_endpoint,
        proto::product_category_parents_service_client::ProductCategoryParentsServiceClient,
    };
    use rustok_api::PortErrorKind;
    use tonic::{
        Code, Request,
        metadata::{Ascii, MetadataValue},
        transport::Channel,
    };

    #[derive(Clone)]
    pub struct GrpcProductCategoryParentsProvider {
        client: ProductCategoryParentsServiceClient<Channel>,
        credential: MetadataValue<Ascii>,
    }

    impl GrpcProductCategoryParentsProvider {
        pub fn new(
            endpoint: &str,
            token: &str,
            allow_loopback: bool,
            ca_pem: Option<&[u8]>,
        ) -> Result<Self, PortError> {
            let client = ProductCategoryParentsServiceClient::new(
                connection_endpoint(endpoint, allow_loopback, ca_pem)?.connect_lazy(),
            )
            .max_encoding_message_size(MAX_REQUEST)
            .max_decoding_message_size(MAX_RESPONSE);
            Ok(Self {
                client,
                credential: authorization(token)?,
            })
        }
    }

    #[async_trait::async_trait]
    impl ProductCategoryParentsReadPort for GrpcProductCategoryParentsProvider {
        async fn read_product_category_parents(
            &self,
            context: PortContext,
            category_ids: Vec<Uuid>,
        ) -> Result<BTreeMap<Uuid, Option<Uuid>>, PortError> {
            authorize_product_category_parents_read(&context)?;
            validate_product_category_parent_ids(&category_ids)?;
            let deadline_ms = context.deadline_ms.unwrap_or_default().min(30_000);
            let duration = timeout(deadline_ms)?;
            let wire = ReadProductCategoryParentsRequest {
                tenant_id: context.tenant_id,
                category_ids: category_ids
                    .iter()
                    .map(|id| id.as_bytes().to_vec())
                    .collect(),
                correlation_id: context.correlation_id,
                traceparent: context.traceparent,
                causation_id: context.causation_id,
                deadline_ms,
            };
            validate_context(&wire)?;
            let mut request = Request::new(wire);
            request
                .metadata_mut()
                .insert(AUTHORIZATION, self.credential.clone());
            request.set_timeout(duration);
            let mut client = self.client.clone();
            let response = tokio::time::timeout(duration, client.read_parents(request))
                .await
                .map_err(|_| {
                    PortError::timeout(
                        "taxonomy.product_category_parents_deadline",
                        "Taxonomy hierarchy deadline elapsed",
                    )
                })?
                .map_err(|error| {
                    let kind = match error.code() {
                        Code::Cancelled | Code::DeadlineExceeded => PortErrorKind::Timeout,
                        Code::Unavailable | Code::ResourceExhausted | Code::Unimplemented => {
                            PortErrorKind::Unavailable
                        }
                        Code::Unauthenticated | Code::PermissionDenied => PortErrorKind::Forbidden,
                        Code::InvalidArgument => PortErrorKind::Validation,
                        Code::Aborted | Code::FailedPrecondition => PortErrorKind::Conflict,
                        _ => PortErrorKind::InvariantViolation,
                    };
                    let retryable =
                        matches!(kind, PortErrorKind::Timeout | PortErrorKind::Unavailable)
                            && error.code() != Code::Unimplemented;
                    PortError::new(
                        kind,
                        "taxonomy.product_category_parents_rpc_failed",
                        "Taxonomy hierarchy read failed",
                        retryable,
                    )
                })?
                .into_inner();
            let invalid = || {
                PortError::invariant_violation(
                    "taxonomy.product_category_parents_invalid",
                    "Taxonomy returned an invalid hierarchy projection",
                )
            };
            if !response
                .parents
                .iter()
                .map(|row| uuid(&row.category_id))
                .eq(category_ids.iter().copied().map(Some))
            {
                return Err(invalid());
            }
            response
                .parents
                .into_iter()
                .zip(category_ids)
                .map(|(row, id)| {
                    let parent = row
                        .parent_id
                        .as_deref()
                        .map(|bytes| {
                            uuid(bytes)
                                .filter(|parent| *parent != id)
                                .ok_or_else(invalid)
                        })
                        .transpose()?;
                    Ok((id, parent))
                })
                .collect()
        }
    }
}

#[cfg(feature = "grpc-client")]
pub use client::GrpcProductCategoryParentsProvider;

#[cfg(feature = "grpc-server")]
mod server {
    use super::*;
    use crate::TAXONOMY_PRODUCT_CATEGORY_PARENTS_READ_CLAIM;
    use crate::grpc::{
        proto::{
            ProductCategoryParent, ReadProductCategoryParentsResponse,
            product_category_parents_service_server::{
                ProductCategoryParentsService, ProductCategoryParentsServiceServer,
            },
        },
        server::CredentialScope,
        status_code,
    };
    use rustok_api::PortActor;
    use std::sync::Arc;
    use tonic::{Request, Response, Status};

    pub struct ProductCategoryParentsGrpcService {
        scope: CredentialScope,
        owner: Arc<dyn ProductCategoryParentsReadPort>,
    }

    impl ProductCategoryParentsGrpcService {
        pub fn new(
            owner: Arc<dyn ProductCategoryParentsReadPort>,
            token: &str,
            tenants: impl IntoIterator<Item = Uuid>,
        ) -> Result<Self, PortError> {
            Ok(Self {
                scope: CredentialScope::new(token, tenants)?,
                owner,
            })
        }

        pub fn into_server(self) -> ProductCategoryParentsServiceServer<Self> {
            ProductCategoryParentsServiceServer::new(self)
                .max_decoding_message_size(MAX_REQUEST)
                .max_encoding_message_size(MAX_RESPONSE)
        }
    }

    #[tonic::async_trait]
    impl ProductCategoryParentsService for ProductCategoryParentsGrpcService {
        async fn read_parents(
            &self,
            request: Request<ReadProductCategoryParentsRequest>,
        ) -> Result<Response<ReadProductCategoryParentsResponse>, Status> {
            self.scope.authenticate(&request)?;
            let wire = request.into_inner();
            let tenant = self.scope.tenant(&wire.tenant_id)?;
            let duration = timeout(wire.deadline_ms).map_err(port_status)?;
            validate_context(&wire).map_err(port_status)?;
            if wire.category_ids.len() > crate::MAX_PRODUCT_CATEGORY_PARENT_IDS {
                return Err(Status::invalid_argument(
                    "Taxonomy hierarchy membership exceeds the limit",
                ));
            }
            let ids = wire
                .category_ids
                .iter()
                .map(|id| {
                    uuid(id).ok_or_else(|| {
                        Status::invalid_argument("Taxonomy category identity is invalid")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            validate_product_category_parent_ids(&ids).map_err(port_status)?;
            let mut context = PortContext::new(
                tenant.to_string(),
                PortActor::service("product.taxonomy.category_parents"),
                rustok_api::PLATFORM_FALLBACK_LOCALE,
                wire.correlation_id,
            )
            .with_claim(TAXONOMY_PRODUCT_CATEGORY_PARENTS_READ_CLAIM)
            .with_deadline(duration);
            context.traceparent = wire.traceparent;
            context.causation_id = wire.causation_id;
            let parents = tokio::time::timeout(
                duration,
                self.owner
                    .read_product_category_parents(context, ids.clone()),
            )
            .await
            .map_err(|_| Status::deadline_exceeded("Taxonomy hierarchy read timed out"))?
            .map_err(port_status)?;
            if parents.len() != ids.len() {
                return Err(Status::internal("Taxonomy hierarchy membership mismatch"));
            }
            let parents = ids
                .into_iter()
                .map(|id| {
                    let parent = parents.get(&id).ok_or_else(|| {
                        Status::internal("Taxonomy hierarchy membership mismatch")
                    })?;
                    Ok::<_, Status>(ProductCategoryParent {
                        category_id: id.as_bytes().to_vec(),
                        parent_id: parent.map(|id| id.as_bytes().to_vec()),
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Response::new(ReadProductCategoryParentsResponse {
                parents,
            }))
        }
    }

    fn port_status(error: PortError) -> Status {
        Status::new(status_code(&error.kind), "Taxonomy hierarchy read failed")
    }
}

#[cfg(feature = "grpc-server")]
pub use server::ProductCategoryParentsGrpcService;
