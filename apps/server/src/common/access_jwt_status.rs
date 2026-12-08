//! Replica-local, public-only Auth observation shared by operator transports.

use async_graphql::SimpleObject;
use serde::Serialize;

/// The access signer observed on the replica answering this request.
#[derive(Debug, Clone, SimpleObject, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessJwtSigningStatus {
    /// Decimal generation; a GraphQL Int cannot represent all valid values.
    pub generation: String,
    /// None means this replica has no usable JWT lease.
    pub signer: Option<AccessJwtSigner>,
}

#[derive(Debug, Clone, SimpleObject, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessJwtSigner {
    pub kid: String,
    pub algorithm: String,
    /// Verification-only keys are not selectable signing candidates.
    pub verification_only: Vec<AccessJwtVerifier>,
}

#[derive(Debug, Clone, SimpleObject, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessJwtVerifier {
    pub kid: String,
    pub algorithm: String,
    /// Exclusive Unix timestamp in seconds, serialized losslessly.
    pub verify_until: String,
}

impl From<rustok_auth::JwtAccessSigningObservation> for AccessJwtSigningStatus {
    fn from(observed: rustok_auth::JwtAccessSigningObservation) -> Self {
        Self {
            generation: observed.generation.to_string(),
            signer: observed.signer.map(|signer| AccessJwtSigner {
                kid: signer.kid,
                algorithm: signer.algorithm.to_owned(),
                verification_only: signer
                    .verification_only
                    .into_iter()
                    .map(|key| AccessJwtVerifier {
                        kid: key.kid,
                        algorithm: key.algorithm.to_owned(),
                        verify_until: key.verify_until.to_string(),
                    })
                    .collect(),
            }),
        }
    }
}
