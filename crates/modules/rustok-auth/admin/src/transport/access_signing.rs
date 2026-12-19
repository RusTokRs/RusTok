use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningKey {
    pub kid: String,
    pub algorithm: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessSigner {
    pub kid: String,
    pub algorithm: String,
    pub verification_only: Vec<SigningKey>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AccessSigningStatus {
    pub generation: String,
    pub signer: Option<AccessSigner>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct AccessSigningSelection {
    pub generation: String,
    pub kid: String,
}

impl AccessSigningStatus {
    /// Only an exact, unambiguous verification-only key from the observed
    /// generation may become a preflight or activation intent.
    pub fn selection_for(&self, kid: &str) -> Option<AccessSigningSelection> {
        let signer = self.signer.as_ref()?;
        if signer.kid == kid
            || signer
                .verification_only
                .iter()
                .filter(|key| key.kid == kid)
                .count()
                != 1
        {
            return None;
        }
        let selection = AccessSigningSelection {
            generation: self.generation.clone(),
            kid: kid.to_owned(),
        };
        selection.command_arguments()?;
        Some(selection)
    }
}

impl AccessSigningSelection {
    /// These two values are the only server metadata copied to a shell command.
    pub fn command_arguments(&self) -> Option<String> {
        let generation = self.generation.parse::<u64>().ok().filter(|value| {
            *value > 0 && *value < i64::MAX as u64 && value.to_string() == self.generation
        })?;
        if self.kid.is_empty()
            || self.kid.len() > 64
            || !self
                .kid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return None;
        }
        Some(format!(
            "--expected-generation={generation} --kid={}",
            self.kid
        ))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessSigningReview {
    pub access_jwt_signing_status: Option<AccessSigningStatus>,
    #[serde(default)]
    pub isolated_access_jwt_promotion_ready: bool,
    #[serde(default)]
    pub dev_access_jwt_activation_available: bool,
}

impl AccessSigningReview {
    pub fn reviewed_arguments(&self, selection: &AccessSigningSelection) -> Option<String> {
        let observation = self.access_jwt_signing_status.as_ref()?;
        if !self.isolated_access_jwt_promotion_ready
            || observation.selection_for(&selection.kid).as_ref() != Some(selection)
        {
            return None;
        }
        selection.command_arguments()
    }
}

pub async fn review_access_signing(
    selection: Option<AccessSigningSelection>,
    _token: Option<String>,
    _tenant: Option<String>,
) -> Result<Option<AccessSigningReview>, String> {
    #[cfg(all(target_arch = "wasm32", feature = "csr", not(feature = "hydrate")))]
    {
        const STATUS: &str = "query AccessSigningStatus { accessJwtSigningStatus { generation signer { kid algorithm verificationOnly { kid algorithm } } } }";
        const REVIEW: &str = "query AccessSigningReview($generation: String!, $kid: String!) { accessJwtSigningStatus { generation signer { kid algorithm verificationOnly { kid algorithm } } } isolatedAccessJwtPromotionReady(expectedGeneration: $generation, kid: $kid) devAccessJwtActivationAvailable(expectedGeneration: $generation, kid: $kid) }";
        let result = if let Some(selection) = selection {
            super::request(REVIEW, selection, _token, _tenant).await
        } else {
            super::request(STATUS, (), _token, _tenant).await
        };
        result.map(Some).map_err(|error| error.to_string())
    }
    #[cfg(not(all(target_arch = "wasm32", feature = "csr", not(feature = "hydrate"))))]
    {
        access_signing_review_native(selection)
            .await
            .map_err(|error| error.to_string())
    }
}

#[leptos::prelude::server(prefix = "/api/fn", endpoint = "auth/access-signing-review")]
async fn access_signing_review_native(
    selection: Option<AccessSigningSelection>,
) -> Result<Option<AccessSigningReview>, leptos::prelude::ServerFnError> {
    use leptos::prelude::{ServerFnError, use_context};
    use rustok_api::{HostAuthority, HostAuthorityContext, HostRuntimeContext};

    let Ok(authority) = leptos_axum::extract::<HostAuthorityContext>().await else {
        return Ok(None);
    };
    if !authority.allows(HostAuthority::Read) {
        return Ok(None);
    }
    let unavailable = || ServerFnError::new("Access signing review is unavailable");
    let runtime = use_context::<HostRuntimeContext>().ok_or_else(unavailable)?;
    let view = runtime
        .shared_get::<rustok_auth::JwtLeaseReadiness>()
        .ok_or_else(unavailable)?;

    let (ready, can_activate) = if let Some(selection) = selection {
        if selection.command_arguments().is_none() {
            return Err(ServerFnError::new("Invalid access key selection"));
        }
        let generation = selection.generation.parse().map_err(|_| unavailable())?;
        let observer = runtime
            .shared_get::<rustok_auth::JwtOperationalMetrics>()
            .ok_or_else(unavailable)?;
        let ready = observer
            .isolated_access_promotion_ready(generation, &selection.kid)
            .await
            .map_err(|_| unavailable())?;
        let mut can_activate = false;
        if ready
            && authority.allows(HostAuthority::Manage)
            && let Some(control) = runtime.shared_get::<rustok_auth::SharedAccessActivation>()
        {
            let selection =
                rustok_auth::AccessActivationSelection::parse(&selection.generation, selection.kid)
                    .ok_or_else(unavailable)?;
            can_activate = control.0.prepared_for(&selection).await;
        }
        (ready, can_activate)
    } else {
        (false, false)
    };
    // Read after any async preflight. The client also checks that the
    // observed generation still matches the selection.
    let observed = view
        .access_signing_observation()
        .map_err(|_| unavailable())?;
    Ok(Some(AccessSigningReview {
        access_jwt_signing_status: Some(AccessSigningStatus {
            generation: observed.generation.to_string(),
            signer: observed.signer.map(|signer| AccessSigner {
                kid: signer.kid,
                algorithm: signer.algorithm.to_owned(),
                verification_only: signer
                    .verification_only
                    .into_iter()
                    .map(|key| SigningKey {
                        kid: key.kid,
                        algorithm: key.algorithm.to_owned(),
                    })
                    .collect(),
            }),
        }),
        isolated_access_jwt_promotion_ready: ready,
        dev_access_jwt_activation_available: can_activate,
    }))
}

pub async fn activate_access_signing(
    selection: AccessSigningSelection,
    _token: Option<String>,
    _tenant: Option<String>,
) -> String {
    #[cfg(all(target_arch = "wasm32", feature = "csr", not(feature = "hydrate")))]
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Response {
            activate_dev_access_jwt: String,
        }
        const MUTATION: &str = "mutation ActivateDevAccessJwt($generation: String!, $kid: String!) { activateDevAccessJwt(expectedGeneration: $generation, kid: $kid) }";
        super::request::<_, Response>(MUTATION, selection, _token, _tenant)
            .await
            .map(|r| r.activate_dev_access_jwt)
            .unwrap_or_else(|_| "unconfirmed".into())
    }
    #[cfg(not(all(target_arch = "wasm32", feature = "csr", not(feature = "hydrate"))))]
    {
        activate_access_signing_native(selection)
            .await
            .unwrap_or_else(|_| "unconfirmed".into())
    }
}

#[leptos::prelude::server(prefix = "/api/fn", endpoint = "auth/activate-dev-access-signing")]
async fn activate_access_signing_native(
    selection: AccessSigningSelection,
) -> Result<String, leptos::prelude::ServerFnError> {
    use leptos::prelude::{ServerFnError, use_context};
    use rustok_api::{HostAuthority, HostAuthorityContext, HostRuntimeContext};

    let denied = || ServerFnError::new("Same-origin host operator request required");
    let authority = leptos_axum::extract::<HostAuthorityContext>()
        .await
        .map_err(|_| denied())?;
    if !authority.allows(HostAuthority::Manage) {
        return Err(denied());
    }
    rustok_auth_ui::ui::leptos::ssr::require_same_origin_rpc().await?;
    let selection =
        rustok_auth::AccessActivationSelection::parse(&selection.generation, selection.kid)
            .ok_or_else(|| ServerFnError::new("Invalid access key selection"))?;
    let control = use_context::<HostRuntimeContext>()
        .and_then(|runtime| runtime.shared_get::<rustok_auth::SharedAccessActivation>())
        .ok_or_else(|| ServerFnError::new("Local JWT activation is not enabled"))?;
    Ok(control
        .0
        .activate(authority.actor_id(), selection)
        .await
        .as_str()
        .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_must_be_unique_and_not_the_active_signer() {
        let mut status = AccessSigningStatus {
            generation: "8".into(),
            signer: Some(AccessSigner {
                kid: "active".into(),
                algorithm: "RS256".into(),
                verification_only: vec![SigningKey {
                    kid: "next".into(),
                    algorithm: "RS256".into(),
                }],
            }),
        };
        assert!(status.selection_for("next").is_some());
        assert!(status.selection_for("missing").is_none());
        let signer = status.signer.as_mut().unwrap();
        signer.verification_only.push(SigningKey {
            kid: "active".into(),
            algorithm: "RS256".into(),
        });
        signer.verification_only.push(SigningKey {
            kid: "next".into(),
            algorithm: "RS256".into(),
        });
        assert!(status.selection_for("active").is_none());
        assert!(status.selection_for("next").is_none());
    }

    #[test]
    fn operator_arguments_require_exact_approved_generation_and_safe_key_id() {
        let selection = AccessSigningSelection {
            generation: "8".into(),
            kid: "-next".into(),
        };
        let mut review = AccessSigningReview {
            access_jwt_signing_status: Some(AccessSigningStatus {
                generation: "8".into(),
                signer: Some(AccessSigner {
                    kid: "current".into(),
                    algorithm: "RS256".into(),
                    verification_only: vec![SigningKey {
                        kid: "-next".into(),
                        algorithm: "ES256".into(),
                    }],
                }),
            }),
            isolated_access_jwt_promotion_ready: false,
            dev_access_jwt_activation_available: false,
        };
        assert_eq!(review.reviewed_arguments(&selection), None);
        review.isolated_access_jwt_promotion_ready = true;
        assert_eq!(
            review.reviewed_arguments(&selection).as_deref(),
            Some("--expected-generation=8 --kid=-next"),
        );
        review
            .access_jwt_signing_status
            .as_mut()
            .unwrap()
            .generation = "9".into();
        assert_eq!(review.reviewed_arguments(&selection), None);

        for (generation, kid) in [
            ("08", "ok"),
            ("8\n", "ok"),
            ("9223372036854775807", "ok"),
            ("8", "name\n"),
            ("8", "name;command"),
        ] {
            assert_eq!(
                AccessSigningSelection {
                    generation: generation.into(),
                    kid: kid.into(),
                }
                .command_arguments(),
                None
            );
        }
    }
}
