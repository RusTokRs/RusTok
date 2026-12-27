//! Presentation state for a one-shot request. A lost response never becomes
//! a new mutation identity; only a confirmed terminal status unlocks a
//! previously admitted or uncertain request.
use rustok_backup_ports::{
    BackupManualCaptureError, BackupManualCaptureRequest, BackupManualCaptureSettings,
    BackupManualCaptureStatus, ManualCaptureState,
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManualAction {
    Load,
    Submit,
    Observe,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManualOperation {
    Load,
    Submit {
        request: BackupManualCaptureRequest,
        retry: bool,
    },
    Observe {
        id: Uuid,
        vault: Option<Uuid>,
    },
    Cancel {
        id: Uuid,
        vault: Option<Uuid>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManualView {
    pub settings: Option<BackupManualCaptureSettings>,
    pub input: String,
    pub attempt: Option<BackupManualCaptureRequest>,
    known: Option<BackupManualCaptureStatus>,
    visible: bool,
    tracked: bool,
    pub error: Option<BackupManualCaptureError>,
}

fn terminal(state: ManualCaptureState) -> bool {
    matches!(
        state,
        ManualCaptureState::Published
            | ManualCaptureState::Abandoned
            | ManualCaptureState::Cancelled
            | ManualCaptureState::Expired
    )
}

fn can_advance(previous: ManualCaptureState, state: ManualCaptureState) -> bool {
    previous == state
        || match previous {
            ManualCaptureState::Pending => true,
            ManualCaptureState::Claimed => matches!(
                state,
                ManualCaptureState::Published | ManualCaptureState::Abandoned
            ),
            _ => false,
        }
}

impl ManualView {
    pub fn observed(&self) -> Option<&BackupManualCaptureStatus> {
        self.known.as_ref().filter(|_| self.visible)
    }
    pub fn can_edit(&self) -> bool {
        self.attempt.is_none()
            && (!self.tracked
                || self
                    .known
                    .as_ref()
                    .is_some_and(|status| terminal(status.state)))
    }
    pub fn edit(&mut self, value: String) {
        if self.can_edit() {
            self.input = value;
            self.known = None;
            self.visible = false;
            self.tracked = false;
            self.error = None;
        }
    }
    pub fn id(&self) -> Option<Uuid> {
        Uuid::parse_str(&self.input)
            .ok()
            .filter(|id| !id.is_nil() && id.to_string() == self.input)
    }
    fn vault(&self) -> Option<Uuid> {
        self.attempt
            .as_ref()
            .map(|r| r.vault_id)
            .or_else(|| self.known.as_ref().map(|s| s.vault_id))
    }
    pub fn can_submit(&self) -> bool {
        self.settings.as_ref().is_some_and(|settings| {
            self.attempt.as_ref().map_or_else(
                || self.input.is_empty() && !self.tracked,
                |request| request.vault_id == settings.vault_id,
            )
        })
    }
    pub fn can_cancel(&self) -> bool {
        self.observed()
            .is_some_and(|status| status.state == ManualCaptureState::Pending)
    }
    pub fn begin(&mut self, action: ManualAction, new_id: Uuid) -> Option<ManualOperation> {
        let operation = match action {
            ManualAction::Load => {
                self.settings = None;
                ManualOperation::Load
            }
            ManualAction::Submit if self.can_submit() => {
                let retry = self.attempt.is_some();
                let request = if let Some(request) = self.attempt.clone() {
                    request
                } else {
                    let request = BackupManualCaptureRequest {
                        request_id: new_id,
                        vault_id: self.settings.as_ref()?.vault_id,
                    };
                    request.validate().ok()?;
                    self.input = request.request_id.to_string();
                    self.attempt = Some(request.clone());
                    self.tracked = true;
                    request
                };
                self.visible = false;
                ManualOperation::Submit { request, retry }
            }
            ManualAction::Observe => {
                let id = self.id()?;
                self.visible = false;
                ManualOperation::Observe {
                    id,
                    vault: self.vault(),
                }
            }
            ManualAction::Cancel if self.can_cancel() => {
                let id = self.id()?;
                self.visible = false;
                ManualOperation::Cancel {
                    id,
                    vault: self.vault(),
                }
            }
            _ => return None,
        };
        self.error = None;
        Some(operation)
    }
    pub fn accept_settings(&mut self, settings: BackupManualCaptureSettings) {
        self.settings = Some(settings);
    }
    pub fn accept_status(
        &mut self,
        status: BackupManualCaptureStatus,
    ) -> Result<bool, BackupManualCaptureError> {
        if self.id() != Some(status.request_id)
            || self.vault().is_some_and(|vault| vault != status.vault_id)
            || self.known.as_ref().is_some_and(|old| {
                old.accepted_epoch != status.accepted_epoch
                    || old.expires_epoch != status.expires_epoch
                    || !can_advance(old.state, status.state)
                    || (old.resolved_epoch.is_some() && old.resolved_epoch != status.resolved_epoch)
                    || (old.claim_id.is_some() && old.claim_id != status.claim_id)
                    || (old.claimed_epoch.is_some() && old.claimed_epoch != status.claimed_epoch)
                    || (old.archive_sha256.is_some() && old.archive_sha256 != status.archive_sha256)
            })
        {
            return Err(BackupManualCaptureError::Unavailable);
        }
        let published = status.state == ManualCaptureState::Published;
        self.known = Some(status);
        self.visible = true;
        self.tracked = true;
        self.attempt = None;
        Ok(published)
    }
    pub fn fail(&mut self, operation: &ManualOperation, error: BackupManualCaptureError) {
        self.error = Some(error);
        if error == BackupManualCaptureError::Forbidden {
            self.settings = None;
            self.visible = false;
        }
        if !matches!(operation, ManualOperation::Load) {
            self.visible = false;
        }
        // A definite first refusal is not an admitted attempt; once uncertain,
        // a later refusal cannot settle the earlier request.
        if matches!(operation, ManualOperation::Submit { retry: false, .. })
            && error != BackupManualCaptureError::Unavailable
        {
            self.attempt = None;
            self.tracked = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lost_response_retains_exact_id_until_observed_terminal() {
        let vault = Uuid::new_v4();
        let id = Uuid::new_v4();
        let mut view = ManualView::default();
        assert!(!view.can_submit());
        view.accept_settings(BackupManualCaptureSettings {
            vault_id: vault,
            capture_authorized: false,
            restore_authorized: false,
        });
        let first = view.begin(ManualAction::Submit, id).unwrap();
        view.fail(&first, BackupManualCaptureError::Unavailable);
        assert!(!view.can_edit());
        view.edit(String::new());
        assert_eq!(view.id(), Some(id));
        let retry = view.begin(ManualAction::Submit, Uuid::new_v4()).unwrap();
        assert_eq!(
            retry,
            ManualOperation::Submit {
                request: BackupManualCaptureRequest {
                    request_id: id,
                    vault_id: vault
                },
                retry: true
            }
        );
        view.fail(&retry, BackupManualCaptureError::Conflict);
        assert!(view.attempt.is_some());
        let status = BackupManualCaptureStatus {
            request_id: id,
            vault_id: vault,
            accepted_epoch: "1000".into(),
            expires_epoch: "1300".into(),
            state: ManualCaptureState::Pending,
            resolved_epoch: None,
            claim_id: None,
            claimed_epoch: None,
            archive_sha256: None,
            capture_authorized: false,
            restore_authorized: false,
        };
        assert!(!view.accept_status(status.clone()).unwrap());
        assert!(!view.can_submit() && view.can_cancel() && !view.can_edit());
        let cancel = view.begin(ManualAction::Cancel, Uuid::nil()).unwrap();
        view.fail(&cancel, BackupManualCaptureError::Unavailable);
        assert!(!view.can_cancel() && !view.can_edit());
        assert_eq!(
            view.accept_status(BackupManualCaptureStatus {
                state: ManualCaptureState::Cancelled,
                resolved_epoch: Some("1100".into()),
                ..status.clone()
            }),
            Ok(false)
        );
        assert!(view.can_edit());
        assert_eq!(
            view.accept_status(status),
            Err(BackupManualCaptureError::Unavailable)
        );
        view.edit(String::new());
        assert!(view.can_submit());
    }
}
