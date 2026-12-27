//! Separate durable complete-release intent on a receipted native server
//! attempt. The current canonical format has no old-format compatibility.
use super::*;
use crate::job::validate_directory;
use std::{fs, path::PathBuf};

const ATTEMPT: &str = "native-release-bundle-attempt.json";
const SIGNED: &str = "native-signed-release-bundle.json";

#[derive(Clone)]
pub(super) struct ReleaseJournal {
    dir: PathBuf,
    server: NativeServerPublicationReceipt,
    qualification: NativeReleaseQualificationCommand,
    lease_id: Uuid,
    worker_id: Uuid,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    qualification: NativeReleaseQualificationCommand,
    publication: NativeServerPublicationCommand,
    lease_id: Uuid,
    worker_id: Uuid,
    payload_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SignedRelease {
    pub(super) command: NativeReleaseAdmissionCommand,
    pub(super) payload_digest: String,
}

pub(super) enum ReleaseJournalState {
    Absent,
    Signed(SignedRelease),
}

fn digest_valid(digest: &str) -> bool {
    digest.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

impl ReleaseJournal {
    pub(super) fn new(
        dir: PathBuf,
        server: NativeServerPublicationReceipt,
        qualification: NativeReleaseQualificationCommand,
        lease: &NativeCandidateLease,
    ) -> Result<Self, NativeServerHandoffError> {
        if qualification.context.validate().is_err()
            || qualification.context.tenant_id.is_some()
            || qualification.build_id != lease.build_id
            || qualification.publication_id != server.command.publication_id
            || server.command.lease_request.build_id != lease.build_id
            || server.command.lease_request.request_id != lease.request_id
            || server.command.lease_id != lease.lease_id
            || server.authority.worker_id != lease.worker_id
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        qualification.test_evidence.validate_for(
            &server.command.artifact,
            &server.command.signature,
            &qualification.build_evidence,
        )?;
        Ok(Self {
            dir,
            server,
            qualification,
            lease_id: lease.lease_id,
            worker_id: lease.worker_id,
        })
    }

    pub(super) fn command(&self) -> &NativeReleaseQualificationCommand {
        &self.qualification
    }

    fn marker(&self, digest: &str) -> Attempt {
        Attempt {
            qualification: self.qualification.clone(),
            publication: self.server.command.clone(),
            lease_id: self.lease_id,
            worker_id: self.worker_id,
            payload_digest: digest.into(),
        }
    }

    fn require_private_directory(&self) -> Result<(), NativeServerHandoffError> {
        validate_directory(&self.dir, "native release attempt directory")?;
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
        Ok(())
    }

    fn read_marker(&self) -> Result<Attempt, NativeServerHandoffError> {
        let marker: Attempt = super::super::journal::read_json(&self.dir.join(ATTEMPT))?;
        if !digest_valid(&marker.payload_digest) || marker != self.marker(&marker.payload_digest) {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        Ok(marker)
    }

    fn check_signed(
        &self,
        marker: &Attempt,
        signed: &SignedRelease,
    ) -> Result<(), NativeServerHandoffError> {
        if signed.command.qualification != self.qualification
            || signed.payload_digest != marker.payload_digest
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        signed
            .command
            .bundle
            .validate_for(&self.server, &self.qualification)?;
        Ok(())
    }

    pub(super) fn inspect(&self) -> Result<ReleaseJournalState, NativeServerHandoffError> {
        self.require_private_directory()?;
        let signed = self.dir.join(SIGNED);
        match fs::symlink_metadata(self.dir.join(ATTEMPT)) {
            Ok(_) => {
                let marker = self.read_marker()?;
                match fs::symlink_metadata(&signed) {
                    Ok(_) => {
                        let recovered = super::super::journal::read_json(&signed)?;
                        self.check_signed(&marker, &recovered)?;
                        fs::File::open(&signed)
                            .and_then(|file| file.sync_all())
                            .map_err(crate::job::io_error)?;
                        fs::File::open(&self.dir)
                            .and_then(|dir| dir.sync_all())
                            .map_err(crate::job::io_error)?;
                        Ok(ReleaseJournalState::Signed(recovered))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        Err(NativeServerHandoffError::UnsettledAttempt)
                    }
                    Err(e) => Err(crate::job::io_error(e).into()),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match fs::symlink_metadata(&signed) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        Ok(ReleaseJournalState::Absent)
                    }
                    Ok(_) => Err(NativeServerHandoffError::InvalidAttempt),
                    Err(e) => Err(crate::job::io_error(e).into()),
                }
            }
            Err(e) => Err(crate::job::io_error(e).into()),
        }
    }

    pub(super) fn reserve(&self, digest: &str) -> Result<(), NativeServerHandoffError> {
        if !digest_valid(digest) || !matches!(self.inspect()?, ReleaseJournalState::Absent) {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        // A competing attempt cannot pass the create-new marker.
        super::super::journal::write_json_new(&self.dir.join(ATTEMPT), &self.marker(digest))
    }

    pub(super) fn store_signed(
        &self,
        command: NativeReleaseAdmissionCommand,
        payload_digest: String,
    ) -> Result<SignedRelease, NativeServerHandoffError> {
        self.require_private_directory()?;
        let signed = SignedRelease {
            command,
            payload_digest,
        };
        self.check_signed(&self.read_marker()?, &signed)?;
        super::super::journal::write_json_new(&self.dir.join(SIGNED), &signed)?;
        Ok(signed)
    }
}

#[cfg(test)]
mod tests;
