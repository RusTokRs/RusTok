/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

//! Product Media caller recovery. The owner receipt remains authoritative.
use super::write_journal::{
    JournalState, ProductWriteScope, RecoveryQueryKey, WriteJournal, WriteJournalError, valid_uuid,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum MediaRequest {
    Add {
        media_id: String,
        position: Option<i32>,
        alt_text: Option<String>,
    },
    UpdateAlt {
        image_id: String,
        alt_text: String,
    },
    Delete {
        image_id: String,
    },
    Reorder {
        image_ids: Vec<String>,
    },
}

fn valid_alt(value: &str) -> bool {
    value.chars().count() <= 255 && !value.contains('\0')
}

impl MediaRequest {
    pub fn valid(&self) -> bool {
        match self {
            Self::Add {
                media_id,
                position,
                alt_text,
            } => {
                valid_uuid(media_id)
                    && position.is_none_or(|value| value >= 0)
                    && alt_text.as_deref().is_none_or(valid_alt)
            }
            Self::UpdateAlt { image_id, alt_text } => valid_uuid(image_id) && valid_alt(alt_text),
            Self::Delete { image_id } => valid_uuid(image_id),
            Self::Reorder { image_ids } => {
                let mut seen = HashSet::new();
                !image_ids.is_empty()
                    && image_ids.len() <= 256
                    && image_ids
                        .iter()
                        .all(|id| valid_uuid(id) && seen.insert(id.as_str()))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum MediaWritePhase {
    Ready,
    Pending { request: MediaRequest },
    Confirmed { request: MediaRequest },
    Rejected { request: MediaRequest },
}

impl MediaWritePhase {
    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending { .. })
    }

    pub fn pending(&self) -> Option<&MediaRequest> {
        match self {
            Self::Pending { request } => Some(request),
            _ => None,
        }
    }
}

impl JournalState for MediaWritePhase {
    type Scope = ProductWriteScope;
    const STORAGE_PREFIX: &'static str = "rustok.product.media_attempt";
    const DOCUMENT_QUERY: RecoveryQueryKey = RecoveryQueryKey::Media;

    fn ready() -> Self {
        Self::Ready
    }
    fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }
    fn is_terminal(&self) -> bool {
        matches!(self, Self::Confirmed { .. } | Self::Rejected { .. })
    }
    #[cfg(any(target_arch = "wasm32", test))]
    fn is_confirmed(&self) -> bool {
        matches!(self, Self::Confirmed { .. })
    }
    fn valid(&self) -> bool {
        match self {
            Self::Ready => true,
            Self::Pending { request }
            | Self::Confirmed { request }
            | Self::Rejected { request } => request.valid(),
        }
    }
    fn can_follow(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Ready, Self::Pending { .. }) => true,
            (
                Self::Pending { request: previous },
                Self::Confirmed { request } | Self::Rejected { request },
            ) => previous == request,
            _ => false,
        }
    }
}

pub(crate) type MediaWriteRecord = WriteJournal<MediaWritePhase>;

impl WriteJournal<MediaWritePhase> {
    pub fn begin_media(
        &self,
        request: MediaRequest,
        locale: String,
    ) -> Result<Self, WriteJournalError> {
        let mut next = self.clone();
        next.scope.locale = locale;
        next.state = MediaWritePhase::Pending { request };
        if self.can_transition_to(&next) {
            Ok(next)
        } else {
            Err(WriteJournalError::Invalid)
        }
    }

    pub fn settle_media(&self, confirmed: bool) -> Result<Self, WriteJournalError> {
        let request = self
            .state
            .pending()
            .ok_or(WriteJournalError::Changed)?
            .clone();
        let mut next = self.clone();
        next.state = if confirmed {
            MediaWritePhase::Confirmed { request }
        } else {
            MediaWritePhase::Rejected { request }
        };
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> ProductWriteScope {
        ProductWriteScope {
            tenant_id: "11111111-1111-1111-1111-111111111111".into(),
            actor_id: "22222222-2222-2222-2222-222222222222".into(),
            product_id: "33333333-3333-3333-3333-333333333333".into(),
            locale: "en".into(),
        }
    }

    fn image() -> String {
        "44444444-4444-4444-4444-444444444444".into()
    }

    #[test]
    fn media_requests_survive_reload_without_rebinding_key_body_or_locale() {
        let requests = [
            MediaRequest::Add {
                media_id: image(),
                position: Some(2),
                alt_text: Some("front".into()),
            },
            MediaRequest::UpdateAlt {
                image_id: image(),
                alt_text: String::new(),
            },
            MediaRequest::Delete { image_id: image() },
            MediaRequest::Reorder {
                image_ids: vec![image()],
            },
        ];
        for request in requests {
            let ready = MediaWriteRecord::new(scope()).unwrap();
            let pending = ready.begin_media(request.clone(), "ru".into()).unwrap();
            let restored = MediaWriteRecord::decode(&pending.encode().unwrap(), &scope()).unwrap();
            assert_eq!(restored.intent, pending.intent);
            assert_eq!(restored.scope.locale, "ru");
            assert_eq!(restored.state.pending(), Some(&request));
            assert!(restored.begin_media(request.clone(), "en".into()).is_err());
            let terminal = restored.settle_media(true).unwrap();
            assert!(restored.can_transition_to(&terminal));
            assert!(!terminal.can_restore(&restored));
            let fresh = terminal.fresh("en".into()).unwrap();
            assert_ne!(fresh.intent, restored.intent);
            assert_eq!(fresh.document_intent, restored.document_intent);
        }
    }

    #[test]
    fn media_pending_cannot_be_rebased_or_settled_with_another_body() {
        let ready = MediaWriteRecord::new(scope()).unwrap();
        let pending = ready
            .begin_media(
                MediaRequest::UpdateAlt {
                    image_id: image(),
                    alt_text: "first".into(),
                },
                "en".into(),
            )
            .unwrap();
        let mut wrong = pending.settle_media(true).unwrap();
        wrong.state = MediaWritePhase::Confirmed {
            request: MediaRequest::UpdateAlt {
                image_id: image(),
                alt_text: "other".into(),
            },
        };
        assert!(!pending.can_transition_to(&wrong));
        let mut wrong_scope = scope();
        wrong_scope.actor_id = image();
        assert!(MediaWriteRecord::decode(&pending.encode().unwrap(), &wrong_scope).is_err());
        assert!(pending.fresh("en".into()).is_err());
        assert!(pending.can_transition_to(&pending.settle_media(false).unwrap()));
    }

    #[test]
    fn media_request_admission_preserves_clear_and_rejects_invalid_input() {
        assert!(
            MediaRequest::UpdateAlt {
                image_id: image(),
                alt_text: String::new()
            }
            .valid()
        );
        assert!(
            !MediaRequest::UpdateAlt {
                image_id: image(),
                alt_text: "x".repeat(256)
            }
            .valid()
        );
        assert!(
            !MediaRequest::UpdateAlt {
                image_id: image(),
                alt_text: "\0".into()
            }
            .valid()
        );
        assert!(
            !MediaRequest::Add {
                media_id: image(),
                position: Some(-1),
                alt_text: None,
            }
            .valid()
        );
        assert!(
            !MediaRequest::Reorder {
                image_ids: vec![image(), image()]
            }
            .valid()
        );
    }
}
