//! Private successor pipe, deliberately incompatible with first-install W/T.
use std::io::{self, BufRead};
use uuid::Uuid;

/// Local delivery hint emitted by the operator CLI after the owner records a
/// launch decision. It is not authority to spawn a process: the retained
/// supervisor must match its clean-exit receipt and claim via execution mTLS.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeUpdateLaunchHandoff {
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub node_id: Uuid,
    pub operations_release_id: Uuid,
    pub drain_evidence_digest: String,
    pub signed_evidence_digest: String,
    pub launch_file_digest: String,
    pub expires_unix_ms: i64,
}

/// Local delivery only. The successor must consume the exact, still-live
/// owner record before it starts a worker or opens its diagnostic listener.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeUpdateWorkerHandoff {
    pub rollout_id: Uuid,
    pub admission: ManagedUpdateWorkerAdmission,
    pub expires_unix_ms: i64,
}

pub const MANAGED_UPDATE_WORKER_FRAME_MAX: usize = 512;
const PREFIX: u8 = b'U';
const RECOVERY_WORKER_PREFIX: u8 = b'R';
const TRAFFIC_PREFIX: u8 = b'V';
const RECOVERY_TRAFFIC_PREFIX: u8 = b'X';
const SERVING_PREFIX: u8 = b'Q';
const RECOVERY_SERVING_PREFIX: u8 = b'Y';

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedUpdateWorkerAdmission {
    pub launch_dispatch: Uuid,
    pub process_id: u32,
    pub admission_key: Uuid,
    pub worker_evidence_digest: String,
}

impl ManagedUpdateWorkerAdmission {
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        self.encode_for(PREFIX)
    }

    pub fn encode_recovery(&self) -> io::Result<Vec<u8>> {
        self.encode_for(RECOVERY_WORKER_PREFIX)
    }

    fn encode_for(&self, prefix: u8) -> io::Result<Vec<u8>> {
        self.validate()?;
        encode_frame(prefix, self)
    }

    /// One bounded line, with an unambiguous clean EOF before the prefix.
    pub fn read(input: impl BufRead) -> io::Result<Option<Self>> {
        Self::read_for(PREFIX, input)
    }

    pub fn read_recovery(input: impl BufRead) -> io::Result<Option<Self>> {
        Self::read_for(RECOVERY_WORKER_PREFIX, input)
    }

    fn read_for(prefix: u8, input: impl BufRead) -> io::Result<Option<Self>> {
        let frame: Option<Self> = read_frame(prefix, input)?;
        if let Some(frame) = &frame {
            frame.validate()?;
        }
        Ok(frame)
    }

    fn validate(&self) -> io::Result<()> {
        if self.process_id == 0
            || self.launch_dispatch.is_nil()
            || self.admission_key.is_nil()
            || self.launch_dispatch == self.admission_key
            || !valid_digest(&self.worker_evidence_digest)
        {
            return Err(invalid_frame());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedUpdateTrafficAdmission {
    pub launch_dispatch: Uuid,
    pub process_id: u32,
    pub worker_admission_key: Uuid,
    pub decision_key: Uuid,
    pub attestation_digest: String,
    pub loopback_port: u16,
}

impl ManagedUpdateTrafficAdmission {
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        self.encode_for(TRAFFIC_PREFIX)
    }

    pub fn encode_recovery(&self) -> io::Result<Vec<u8>> {
        self.encode_for(RECOVERY_TRAFFIC_PREFIX)
    }

    fn encode_for(&self, prefix: u8) -> io::Result<Vec<u8>> {
        self.validate()?;
        encode_frame(prefix, self)
    }

    pub fn read(input: impl BufRead) -> io::Result<Option<Self>> {
        Self::read_for(TRAFFIC_PREFIX, input)
    }

    pub fn read_recovery(input: impl BufRead) -> io::Result<Option<Self>> {
        Self::read_for(RECOVERY_TRAFFIC_PREFIX, input)
    }

    fn read_for(prefix: u8, input: impl BufRead) -> io::Result<Option<Self>> {
        let frame: Option<Self> = read_frame(prefix, input)?;
        if let Some(frame) = &frame {
            frame.validate()?;
        }
        Ok(frame)
    }

    fn validate(&self) -> io::Result<()> {
        if self.process_id == 0
            || self.loopback_port == 0
            || [
                self.launch_dispatch,
                self.worker_admission_key,
                self.decision_key,
            ]
            .iter()
            .any(Uuid::is_nil)
            || self.launch_dispatch == self.worker_admission_key
            || [self.launch_dispatch, self.worker_admission_key].contains(&self.decision_key)
            || !valid_digest(&self.attestation_digest)
        {
            return Err(invalid_frame());
        }
        Ok(())
    }
}

/// One-way handoff from already admitted temporary traffic to an
/// independently issued owner lease. The frame itself carries no deadline.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedUpdateServingAdmission {
    pub launch_dispatch: Uuid,
    pub process_id: u32,
    pub traffic_decision_key: Uuid,
    pub lease_key: Uuid,
    pub loopback_port: u16,
}

impl ManagedUpdateServingAdmission {
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        self.encode_for(SERVING_PREFIX)
    }

    pub fn encode_recovery(&self) -> io::Result<Vec<u8>> {
        self.encode_for(RECOVERY_SERVING_PREFIX)
    }

    fn encode_for(&self, prefix: u8) -> io::Result<Vec<u8>> {
        self.validate()?;
        encode_frame(prefix, self)
    }

    pub fn read(input: impl BufRead) -> io::Result<Option<Self>> {
        Self::read_for(SERVING_PREFIX, input)
    }

    pub fn read_recovery(input: impl BufRead) -> io::Result<Option<Self>> {
        Self::read_for(RECOVERY_SERVING_PREFIX, input)
    }

    fn read_for(prefix: u8, input: impl BufRead) -> io::Result<Option<Self>> {
        let frame: Option<Self> = read_frame(prefix, input)?;
        if let Some(frame) = &frame {
            frame.validate()?;
        }
        Ok(frame)
    }

    fn validate(&self) -> io::Result<()> {
        if self.process_id == 0
            || self.loopback_port == 0
            || [
                self.launch_dispatch,
                self.traffic_decision_key,
                self.lease_key,
            ]
            .iter()
            .any(Uuid::is_nil)
            || self.launch_dispatch == self.traffic_decision_key
            || [self.launch_dispatch, self.traffic_decision_key].contains(&self.lease_key)
        {
            return Err(invalid_frame());
        }
        Ok(())
    }
}

fn encode_frame(prefix: u8, value: &impl serde::Serialize) -> io::Result<Vec<u8>> {
    let mut frame = vec![prefix];
    serde_json::to_writer(&mut frame, value).map_err(|_| invalid_frame())?;
    frame.push(b'\n');
    if frame.len() > MANAGED_UPDATE_WORKER_FRAME_MAX {
        return Err(invalid_frame());
    }
    Ok(frame)
}

fn read_frame<T: serde::de::DeserializeOwned>(
    expected: u8,
    mut input: impl BufRead,
) -> io::Result<Option<T>> {
    let mut prefix = [0];
    if input.read(&mut prefix)? == 0 {
        return Ok(None);
    }
    if prefix[0] != expected {
        return Err(invalid_frame());
    }
    let mut payload = Vec::new();
    input
        .take(MANAGED_UPDATE_WORKER_FRAME_MAX as u64)
        .read_until(b'\n', &mut payload)?;
    if payload.len() >= MANAGED_UPDATE_WORKER_FRAME_MAX || payload.last() != Some(&b'\n') {
        return Err(invalid_frame());
    }
    serde_json::from_slice(&payload)
        .map(Some)
        .map_err(|_| invalid_frame())
}

fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}

fn invalid_frame() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid successor control frame",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_serving_frame_cannot_enter_update_or_temporary_traffic() {
        let serving = ManagedUpdateServingAdmission {
            launch_dispatch: Uuid::new_v4(),
            process_id: 42,
            traffic_decision_key: Uuid::new_v4(),
            lease_key: Uuid::new_v4(),
            loopback_port: 4852,
        };
        let recovery = serving.encode_recovery().unwrap();
        let update = serving.encode().unwrap();
        assert_eq!(
            ManagedUpdateServingAdmission::read_recovery(recovery.as_slice()).unwrap(),
            Some(serving)
        );
        assert!(ManagedUpdateServingAdmission::read(recovery.as_slice()).is_err());
        assert!(ManagedUpdateServingAdmission::read_recovery(update.as_slice()).is_err());
        assert!(ManagedUpdateTrafficAdmission::read_recovery(recovery.as_slice()).is_err());
        assert!(
            ManagedUpdateServingAdmission::read_recovery(&recovery[..recovery.len() - 1]).is_err()
        );
        assert!(
            ManagedUpdateServingAdmission::read_recovery(std::io::empty())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn recovery_traffic_frames_are_not_update_or_worker_frames() {
        let traffic = ManagedUpdateTrafficAdmission {
            launch_dispatch: Uuid::new_v4(),
            process_id: 42,
            worker_admission_key: Uuid::new_v4(),
            decision_key: Uuid::new_v4(),
            attestation_digest: format!("sha256:{}", "a".repeat(64)),
            loopback_port: 4852,
        };
        let recovery = traffic.encode_recovery().unwrap();
        let update = traffic.encode().unwrap();
        assert_eq!(
            ManagedUpdateTrafficAdmission::read_recovery(recovery.as_slice()).unwrap(),
            Some(traffic)
        );
        assert!(ManagedUpdateTrafficAdmission::read(recovery.as_slice()).is_err());
        assert!(ManagedUpdateTrafficAdmission::read_recovery(update.as_slice()).is_err());
        assert!(ManagedUpdateWorkerAdmission::read_recovery(recovery.as_slice()).is_err());
        assert!(
            ManagedUpdateTrafficAdmission::read_recovery(std::io::empty())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn recovery_worker_frames_are_not_update_frames() {
        let worker = ManagedUpdateWorkerAdmission {
            launch_dispatch: Uuid::new_v4(),
            process_id: 42,
            admission_key: Uuid::new_v4(),
            worker_evidence_digest: format!("sha256:{}", "a".repeat(64)),
        };
        let recovery = worker.encode_recovery().unwrap();
        let update = worker.encode().unwrap();
        assert_eq!(
            ManagedUpdateWorkerAdmission::read_recovery(recovery.as_slice()).unwrap(),
            Some(worker)
        );
        assert!(ManagedUpdateWorkerAdmission::read(recovery.as_slice()).is_err());
        assert!(ManagedUpdateWorkerAdmission::read_recovery(update.as_slice()).is_err());
        assert!(
            ManagedUpdateWorkerAdmission::read_recovery(std::io::empty())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn successor_frames_are_bounded_and_do_not_accept_first_install_bytes() {
        let admission = ManagedUpdateWorkerAdmission {
            launch_dispatch: Uuid::new_v4(),
            process_id: 47,
            admission_key: Uuid::new_v4(),
            worker_evidence_digest: format!("sha256:{}", "a".repeat(64)),
        };
        let frame = admission.encode().unwrap();
        assert_eq!(
            ManagedUpdateWorkerAdmission::read(&frame[..]).unwrap(),
            Some(admission)
        );
        assert_eq!(ManagedUpdateWorkerAdmission::read(&b""[..]).unwrap(), None);
        for invalid in [&b"W"[..], &b"T"[..], &frame[..frame.len() - 1]] {
            assert!(ManagedUpdateWorkerAdmission::read(invalid).is_err());
        }
        let mut over = vec![b' '; MANAGED_UPDATE_WORKER_FRAME_MAX + 10];
        over[0] = PREFIX;
        assert!(ManagedUpdateWorkerAdmission::read(&over[..]).is_err());
        let traffic = ManagedUpdateTrafficAdmission {
            launch_dispatch: Uuid::new_v4(),
            process_id: 48,
            worker_admission_key: Uuid::new_v4(),
            decision_key: Uuid::new_v4(),
            attestation_digest: format!("sha256:{}", "b".repeat(64)),
            loopback_port: 8081,
        };
        let packet = traffic.encode().unwrap();
        assert_eq!(
            ManagedUpdateTrafficAdmission::read(packet.as_slice()).unwrap(),
            Some(traffic)
        );
        assert!(ManagedUpdateWorkerAdmission::read(packet.as_slice()).is_err());
        assert!(ManagedUpdateTrafficAdmission::read(frame.as_slice()).is_err());
        assert!(ManagedUpdateTrafficAdmission::read(&b"T"[..]).is_err());
        let serving = ManagedUpdateServingAdmission {
            launch_dispatch: Uuid::new_v4(),
            process_id: 48,
            traffic_decision_key: Uuid::new_v4(),
            lease_key: Uuid::new_v4(),
            loopback_port: 8081,
        };
        let handoff = serving.encode().unwrap();
        assert_eq!(
            ManagedUpdateServingAdmission::read(handoff.as_slice()).unwrap(),
            Some(serving)
        );
        assert!(ManagedUpdateServingAdmission::read(packet.as_slice()).is_err());
        assert!(ManagedUpdateTrafficAdmission::read(handoff.as_slice()).is_err());
    }
}
