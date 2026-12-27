//! Separate durable complete-release intent on a receipted native server
//! attempt. The current canonical format has no old-format compatibility.
use super::*;
use crate::job::validate_directory;
use std::{fs, path::PathBuf};

const ATTEMPT: &str = "native-release-bundle-attempt.json";
const SIGNED: &str = "native-signed-release-bundle.json";

#[derive(Clone)]
pub(in crate::job::native_handoff) struct ReleaseJournal {
    dir: PathBuf,
    server: NativeServerPublicationReceipt,
    request: NativeOwnerReleaseRequest,
    assignment_digest: String,
    lease_id: Uuid,
    worker_id: Uuid,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    request: NativeOwnerReleaseRequest,
    assignment_digest: String,
    publication: NativeServerPublicationCommand,
    lease_id: Uuid,
    worker_id: Uuid,
    payload_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::job::native_handoff) struct SignedRelease {
    pub(in crate::job::native_handoff) command: NativeOwnerAdmitRequest,
    pub(in crate::job::native_handoff) payload_digest: String,
}

pub(in crate::job::native_handoff) enum ReleaseJournalState {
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
    pub(in crate::job::native_handoff) fn new_local(
        dir: PathBuf,
        server: NativeServerPublicationReceipt,
        qualification: NativeReleaseQualificationCommand,
        lease: &NativeCandidateLease,
    ) -> Result<Self, NativeServerHandoffError> {
        if qualification.context.validate().is_err() || qualification.context.tenant_id.is_some() {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        // Preserve exact local audit context as a digest. A remote journal
        // cannot fabricate or deserialize that owner-only context.
        let binding = crate::job::digest_bytes(
            &serde_json::to_vec(&qualification.context)
                .map_err(|_| NativeServerHandoffError::InvalidAttempt)?,
        );
        let request = NativeOwnerReleaseRequest {
            attempt_id: qualification.attempt_id,
            build_id: qualification.build_id,
            publication_id: qualification.publication_id,
            release_request_id: qualification.context.idempotency_key,
            build_evidence: qualification.build_evidence,
            test_evidence: qualification.test_evidence,
        };
        Self::new(dir, server, request, binding, lease)
    }

    pub(in crate::job::native_handoff) fn new_remote(
        dir: PathBuf,
        server: NativeServerPublicationReceipt,
        request: NativeOwnerReleaseRequest,
        lease: &NativeCandidateLease,
    ) -> Result<Self, NativeServerHandoffError> {
        // Bind the reviewed assignment separately from the freshly generated
        // attempt UUID; the marker and signed command pin the attempt itself.
        let binding = crate::job::digest_bytes(
            &serde_json::to_vec(&(
                request.build_id,
                request.publication_id,
                request.release_request_id,
                &request.build_evidence,
                &request.test_evidence,
            ))
            .map_err(|_| NativeServerHandoffError::InvalidAttempt)?,
        );
        Self::new(dir, server, request, binding, lease)
    }

    fn new(
        dir: PathBuf,
        server: NativeServerPublicationReceipt,
        request: NativeOwnerReleaseRequest,
        assignment_digest: String,
        lease: &NativeCandidateLease,
    ) -> Result<Self, NativeServerHandoffError> {
        request.validate()?;
        if request.build_id != lease.build_id
            || request.publication_id != server.command.publication_id
            || server.command.lease_request.build_id != lease.build_id
            || server.command.lease_request.request_id != lease.request_id
            || server.command.lease_id != lease.lease_id
            || server.authority.worker_id != lease.worker_id
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        request.test_evidence.validate_for(
            &server.command.artifact,
            &server.command.signature,
            &request.build_evidence,
        )?;
        Ok(Self {
            dir,
            server,
            request,
            assignment_digest,
            lease_id: lease.lease_id,
            worker_id: lease.worker_id,
        })
    }

    pub(in crate::job::native_handoff) fn command(&self) -> &NativeOwnerReleaseRequest {
        &self.request
    }

    fn marker(&self, digest: &str) -> Attempt {
        Attempt {
            request: self.request.clone(),
            assignment_digest: self.assignment_digest.clone(),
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
        let mut expected = self.marker(&marker.payload_digest);
        expected.request.attempt_id = marker.request.attempt_id;
        if marker.request.attempt_id.is_nil()
            || !digest_valid(&marker.payload_digest)
            || marker != expected
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        Ok(marker)
    }

    fn check_signed(
        &self,
        marker: &Attempt,
        signed: &SignedRelease,
    ) -> Result<(), NativeServerHandoffError> {
        if signed.command.request != marker.request
            || signed.payload_digest != marker.payload_digest
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        signed.command.bundle.validate_evidence_for(
            &self.server,
            &self.request.build_evidence,
            &self.request.test_evidence,
        )?;
        Ok(())
    }

    pub(in crate::job::native_handoff) fn inspect(
        &self,
    ) -> Result<ReleaseJournalState, NativeServerHandoffError> {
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

    pub(in crate::job::native_handoff) fn reserve(
        &self,
        digest: &str,
    ) -> Result<(), NativeServerHandoffError> {
        if !digest_valid(digest) || !matches!(self.inspect()?, ReleaseJournalState::Absent) {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        // A competing attempt cannot pass the create-new marker.
        super::super::journal::write_json_new(&self.dir.join(ATTEMPT), &self.marker(digest))
    }

    pub(in crate::job::native_handoff) fn store_signed(
        &self,
        command: NativeOwnerAdmitRequest,
        payload_digest: String,
    ) -> Result<SignedRelease, NativeServerHandoffError> {
        self.require_private_directory()?;
        let signed = SignedRelease {
            command,
            payload_digest,
        };
        let marker = self.read_marker()?;
        if marker.request != self.request {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        self.check_signed(&marker, &signed)?;
        super::super::journal::write_json_new(&self.dir.join(SIGNED), &signed)?;
        Ok(signed)
    }
}

#[cfg(test)]
mod tests;
