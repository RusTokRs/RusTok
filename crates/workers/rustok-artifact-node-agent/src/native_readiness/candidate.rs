//! Supervisor-owned launch for the non-serving Core diagnostic command only.

use std::{collections::BTreeMap, path::Path, process::Stdio, time::Duration};

use tokio::time::{sleep, timeout};

use crate::native_process::OwnedNativeChild;
use reqwest::{Client, StatusCode};
use rustok_modules::ModuleStaticDistributionAssignmentWorkItem;
use rustok_runtime::NativeRoleProbeSnapshot;
use serde::Deserialize;
use uuid::Uuid;

use super::{NativeReadinessObserver, exact_owned_listener, loopback_reply};
use crate::native_lease::NativeAssignmentLease;

const PREFLIGHT_LIMIT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(125);

const REQUIRED_ENV: &[&str] = &[
    "RUSTOK_ENV",
    "RUSTOK_CONFIG_DIR",
    "RUSTOK_JWT_KEYRING_FILE",
    "DATABASE_URL",
];
const OPTIONAL_ENV: &[&str] = &[
    "JWT_ISSUER",
    "JWT_AUDIENCE",
    "RUSTOK_JWT_SECRET",
    "JWT_EXPIRATION",
    "REFRESH_TOKEN_EXPIRATION",
];

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NativeCandidateStatus {
    Passed,
    Unavailable,
}

/// Point-in-time diagnostic of an exact assignment. The process has been
/// stopped; this is not serving readiness, a slot state, or authority to cut over.
#[derive(Debug)]
pub struct NativeCandidatePreflight {
    pub rollout_id: Uuid,
    pub claim_id: Uuid,
    pub node_id: Uuid,
    pub expected_observation_revision: u64,
    pub artifact_digest: String,
    pub status: NativeCandidateStatus,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateResponse {
    preflight: NativeCandidateStatus,
}

impl NativeReadinessObserver {
    /// Run and reap the exact verified child under the Prepared assignment's
    /// lease. The trusted supervisor supplies an explicit private port and
    /// local config/credentials; no ambient environment is inherited.
    pub async fn run_candidate_preflight(
        &mut self,
        work: &ModuleStaticDistributionAssignmentWorkItem,
        snapshot: &NativeRoleProbeSnapshot,
        port: u16,
        environment: &BTreeMap<String, String>,
    ) -> Result<NativeCandidatePreflight, String> {
        self.validate_prepared_monolith(work, snapshot, port)?;
        validate_environment(environment)?;

        let mut lease = NativeAssignmentLease::new(work);
        lease.renew(&mut self.controller).await?;
        let child = crate::native_process::command(snapshot)
            .map_err(|_| "could not initialize the native candidate process".to_string())?
            .arg("native-candidate")
            .arg(port.to_string())
            .envs(environment)
            .env("DATABASE_AUTO_MIGRATE", "false")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "could not start the verified native candidate".to_string())?;
        let mut child = OwnedNativeChild::from_spawned(child)
            .map_err(|_| "could not own the native candidate process group".to_string())?;
        let checked = timeout(
            PREFLIGHT_LIMIT,
            lease.watch(
                &mut self.controller,
                observe_candidate(&self.http, snapshot, &mut child, port),
            ),
        )
        .await;

        // Even a revoked claim or a timed-out HTTP request must not leave an
        // orphan group. On cancellation the owned wrapper signals its exact
        // Linux group while the leader is still waitable.
        stop_child(&mut child).await?;
        let status =
            checked.map_err(|_| "native candidate preflight timed out".to_string())???;
        lease.renew(&mut self.controller).await?;
        Ok(NativeCandidatePreflight {
            rollout_id: work.rollout.rollout_id,
            claim_id: work.claim_id,
            node_id: self.node_id,
            expected_observation_revision: work.expected_observation_revision,
            artifact_digest: snapshot.artifact_digest().to_owned(),
            status,
        })
    }
}

pub(super) fn validate_environment(environment: &BTreeMap<String, String>) -> Result<(), String> {
    if environment.keys().any(|name| {
        !REQUIRED_ENV.contains(&name.as_str()) && !OPTIONAL_ENV.contains(&name.as_str())
    }) || REQUIRED_ENV.iter().any(|key| {
        environment
            .get(*key)
            .is_none_or(|value| value.trim().is_empty())
    }) || !["RUSTOK_CONFIG_DIR", "RUSTOK_JWT_KEYRING_FILE"]
        .into_iter()
        .all(|key| Path::new(&environment[key]).is_absolute())
    {
        return Err(
            "native candidate requires explicit allowlisted configuration and absolute paths"
                .into(),
        );
    }
    Ok(())
}

async fn observe_candidate(
    http: &Client,
    snapshot: &NativeRoleProbeSnapshot,
    child: &mut OwnedNativeChild,
    port: u16,
) -> Result<NativeCandidateStatus, String> {
    let listener = loop {
        if !matches!(child.is_running(), Ok(true)) {
            return Err("native candidate process or group is no longer live".into());
        }
        if let Ok(listener) = exact_owned_listener(child, snapshot, port).await {
            break listener;
        }
        sleep(POLL_INTERVAL).await;
    };
    let (code, body) = loopback_reply(http, port, "/health/candidate").await?;
    let status = decode_candidate_response(code, &body)?;
    if exact_owned_listener(child, snapshot, port).await? != listener {
        return Err("native candidate listener changed during preflight".into());
    }
    Ok(status)
}

fn decode_candidate_response(
    code: StatusCode,
    body: &[u8],
) -> Result<NativeCandidateStatus, String> {
    let CandidateResponse { preflight } = serde_json::from_slice(body)
        .map_err(|_| "invalid native candidate diagnostic response".to_string())?;
    match (preflight, code) {
        (NativeCandidateStatus::Passed, StatusCode::OK)
        | (NativeCandidateStatus::Unavailable, StatusCode::SERVICE_UNAVAILABLE) => Ok(preflight),
        _ => Err("native candidate HTTP status disagrees with its response".into()),
    }
}

async fn stop_child(child: &mut OwnedNativeChild) -> Result<(), String> {
    crate::native_process::terminate_owned_child(child)
        .await
        .map(drop)
        .map_err(|_| "could not confirm the native candidate was reaped".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_and_serving_response_contracts_are_distinct() {
        assert_eq!(
            decode_candidate_response(StatusCode::OK, br#"{"preflight":"passed"}"#).unwrap(),
            NativeCandidateStatus::Passed
        );
        assert_eq!(
            decode_candidate_response(
                StatusCode::SERVICE_UNAVAILABLE,
                br#"{"preflight":"unavailable"}"#
            )
            .unwrap(),
            NativeCandidateStatus::Unavailable
        );
        for body in [
            br#"{"status":"ok"}"#.as_slice(),
            br#"{"preflight":"unavailable"}"#,
            br#"{"preflight":"passed","status":"ok"}"#,
        ] {
            assert!(decode_candidate_response(StatusCode::OK, body).is_err());
        }
    }

    #[test]
    fn candidate_env_cannot_override_fencing_or_load_code() {
        // Validation requires absolute paths in the host OS's path syntax.
        let root = std::env::current_dir().expect("absolute test working directory");
        let fixture_path = |name| {
            root.join(name)
                .into_os_string()
                .into_string()
                .expect("UTF-8 test fixture path")
        };
        let mut input = BTreeMap::from([
            ("RUSTOK_ENV".into(), "production".into()),
            ("RUSTOK_CONFIG_DIR".into(), fixture_path("candidate-config")),
            (
                "RUSTOK_JWT_KEYRING_FILE".into(),
                fixture_path("candidate-keyring.json"),
            ),
            (
                "DATABASE_URL".into(),
                "postgres://candidate@localhost/rustok".into(),
            ),
        ]);
        assert!(validate_environment(&input).is_ok());
        for name in ["LD_PRELOAD", "PATH", "DATABASE_AUTO_MIGRATE", "RUSTOK_PORT"] {
            input.insert(name.into(), "value".into());
            assert!(validate_environment(&input).is_err());
            input.remove(name);
        }
        for name in ["RUSTOK_CONFIG_DIR", "RUSTOK_JWT_KEYRING_FILE"] {
            let absolute = input.insert(name.into(), "relative".into()).unwrap();
            assert!(validate_environment(&input).is_err());
            input.insert(name.into(), absolute);
        }
    }
}
