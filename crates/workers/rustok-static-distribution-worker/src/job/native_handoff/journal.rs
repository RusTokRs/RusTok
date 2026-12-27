use super::{NativeServerHandoffError, NativeServerHandoffRequest};
use crate::job::{read_bounded_regular, validate_directory, write_attempt_marker};
use rustok_modules::{
    NativeCandidateLease, NativeReleaseTestEvidenceReference, NativeServerBuildEvidenceReference,
    NativeServerPublicationCommand,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MAX_JOURNAL_BYTES: u64 = 16 * 1024;
const ATTEMPT: &str = "native-publication-attempt.json";
const SIGNED: &str = "native-signed-publication.json";

#[derive(Clone)]
pub(super) struct Journal {
    pub(super) dir: PathBuf,
    pub(super) request: NativeServerHandoffRequest,
    pub(super) lease: NativeCandidateLease,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptMarker {
    attempt_id: Uuid,
    request: NativeServerHandoffRequest,
    lease_id: Uuid,
    worker_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SignedCommand {
    pub(super) command: NativeServerPublicationCommand,
    pub(super) build_evidence: NativeServerBuildEvidenceReference,
    pub(super) release_tests: NativeReleaseTestEvidenceReference,
}

pub(super) enum JournalState {
    Reserved(Uuid),
    Signed(SignedCommand),
}

impl Journal {
    fn marker(&self, attempt_id: Uuid) -> AttemptMarker {
        AttemptMarker {
            attempt_id,
            request: self.request.clone(),
            lease_id: self.lease.lease_id,
            worker_id: self.lease.worker_id,
        }
    }

    pub(super) fn open_or_reserve(
        &self,
        new_attempt_id: Uuid,
    ) -> Result<JournalState, NativeServerHandoffError> {
        validate_directory(&self.dir, "native publication attempt directory")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if fs::metadata(&self.dir)
                .map_err(crate::job::io_error)?
                .permissions()
                .mode()
                & 0o077
                != 0
            {
                return Err(NativeServerHandoffError::InvalidAttempt);
            }
        }
        let marker = self.dir.join(ATTEMPT);
        let signed = self.dir.join(SIGNED);
        match fs::symlink_metadata(&marker) {
            Ok(_) => {
                let stored: AttemptMarker = read_json(&marker)?;
                if stored.attempt_id.is_nil() || stored != self.marker(stored.attempt_id) {
                    return Err(NativeServerHandoffError::InvalidAttempt);
                }
                match fs::symlink_metadata(&signed) {
                    Ok(_) => {
                        let command = read_json(&signed)?;
                        self.check_command(&command, stored.attempt_id)?;
                        // A replay after a crash must establish durability
                        // before it calls the owner again.
                        fs::File::open(&signed)
                            .and_then(|file| file.sync_all())
                            .map_err(crate::job::io_error)?;
                        fs::File::open(&self.dir)
                            .and_then(|dir| dir.sync_all())
                            .map_err(crate::job::io_error)?;
                        Ok(JournalState::Signed(command))
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        Err(NativeServerHandoffError::UnsettledAttempt)
                    }
                    Err(error) => Err(crate::job::io_error(error).into()),
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // No adoption of a workspace or signature created by
                // another attempt, including one with a missing marker.
                if fs::read_dir(&self.dir)
                    .map_err(crate::job::io_error)?
                    .next()
                    .is_some()
                {
                    return Err(NativeServerHandoffError::InvalidAttempt);
                }
                if new_attempt_id.is_nil() {
                    return Err(NativeServerHandoffError::InvalidAttempt);
                }
                write_json_new(&marker, &self.marker(new_attempt_id))?;
                Ok(JournalState::Reserved(new_attempt_id))
            }
            Err(error) => Err(crate::job::io_error(error).into()),
        }
    }

    fn check_command(
        &self,
        signed: &SignedCommand,
        attempt_id: Uuid,
    ) -> Result<(), NativeServerHandoffError> {
        let command = &signed.command;
        if signed
            .release_tests
            .validate_for(
                &command.artifact,
                &command.signature,
                &signed.build_evidence,
            )
            .is_err()
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        if command.attempt_id != attempt_id
            || attempt_id.is_nil()
            || command.publication_id != self.request.publication_id
            || command.lease_request != self.request.lease_request
            || command.lease_id != self.lease.lease_id
            || command.policy_revision != self.request.policy_revision
            || command.artifact.validate().is_err()
            || command.signature.validate().is_err()
            || command.artifact.registry != command.signature.registry
            || command.artifact.repository != command.signature.repository
            || command.artifact.digest == command.signature.digest
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        Ok(())
    }

    pub(super) fn store_signed(
        &self,
        signed: &SignedCommand,
    ) -> Result<(), NativeServerHandoffError> {
        let marker: AttemptMarker = read_json(&self.dir.join(ATTEMPT))?;
        if marker != self.marker(marker.attempt_id) {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        self.check_command(signed, marker.attempt_id)?;
        write_json_new(&self.dir.join(SIGNED), signed)
    }
}

pub(super) fn read_json<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<T, NativeServerHandoffError> {
    let bytes = read_bounded_regular(path, MAX_JOURNAL_BYTES)?;
    serde_json::from_slice(&bytes).map_err(|_| NativeServerHandoffError::InvalidAttempt)
}

pub(super) fn write_json_new<T: Serialize>(
    path: &Path,
    contents: &T,
) -> Result<(), NativeServerHandoffError> {
    let bytes =
        serde_json::to_vec(contents).map_err(|_| NativeServerHandoffError::InvalidAttempt)?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        return Err(NativeServerHandoffError::InvalidAttempt);
    }
    // A torn create-new record fails closed, never permits another signing.
    write_attempt_marker(path, &bytes)?;
    Ok(())
}
