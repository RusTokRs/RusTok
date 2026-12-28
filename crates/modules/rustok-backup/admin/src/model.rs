//! Transport-neutral page navigation, preserving exclusive server cursors.
pub use rustok_backup_ports::{
    BackupArchiveSummary, BackupOverview, BackupOverviewRequest, BackupReadError,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogPage {
    previous: Vec<Option<String>>,
    after: Option<String>,
}

impl CatalogPage {
    pub fn request(&self) -> BackupOverviewRequest {
        BackupOverviewRequest {
            after: self.after.clone(),
            limit: 25,
        }
    }

    pub fn has_previous(&self) -> bool {
        !self.previous.is_empty()
    }

    pub fn next(&mut self, cursor: String) {
        self.previous.push(self.after.replace(cursor));
    }

    pub fn previous(&mut self) {
        if let Some(cursor) = self.previous.pop() {
            self.after = cursor;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_history_uses_exact_previous_pages() {
        let mut page = CatalogPage::default();
        assert_eq!(page.request().after, None);
        assert!(!page.has_previous());
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        page.next(first.clone());
        page.next(second.clone());
        assert_eq!(page.request().after, Some(second));
        page.previous();
        assert_eq!(page.request().after, Some(first));
        page.previous();
        assert_eq!(page.request().after, None);
        page.previous();
        assert!(!page.has_previous());
    }
}

use rustok_backup_ports::{BackupScheduleChangeRequest, BackupScheduleSettings};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleDraft {
    pub enabled: bool,
    pub first_due_utc: String,
    pub interval: String,
    pub vault_id: String,
}

fn format_epoch(epoch: &str) -> String {
    epoch
        .parse::<i64>()
        .ok()
        .and_then(|epoch| chrono::DateTime::from_timestamp(epoch, 0))
        .map(|timestamp| timestamp.format("%Y-%m-%dT%H:%M:%S").to_string())
        .unwrap_or_default()
}

impl ScheduleDraft {
    pub fn from_settings(settings: &BackupScheduleSettings) -> Self {
        if let Some(schedule) = &settings.schedule {
            return Self {
                enabled: schedule.enabled,
                first_due_utc: format_epoch(&schedule.first_due_epoch),
                interval: schedule.interval_hours.to_string(),
                vault_id: schedule.vault_id.to_string(),
            };
        }
        Self {
            enabled: false,
            first_due_utc: format_epoch(
                &settings
                    .observed_epoch
                    .parse::<i64>()
                    .unwrap_or_default()
                    .saturating_add(3600)
                    .min(253402300799)
                    .to_string(),
            ),
            interval: "24".into(),
            vault_id: if settings.enrolled_vault_ids.len() == 1 {
                settings.enrolled_vault_ids[0].to_string()
            } else {
                String::new()
            },
        }
    }
    pub fn from_request(request: &BackupScheduleChangeRequest) -> Self {
        Self {
            enabled: request.enabled,
            first_due_utc: format_epoch(&request.first_due_epoch),
            interval: request.interval_hours.to_string(),
            vault_id: request.vault_id.to_string(),
        }
    }
    pub fn reviewed_change(
        &self,
        settings: &BackupScheduleSettings,
        request_id: Uuid,
    ) -> Option<BackupScheduleChangeRequest> {
        let first = if self.first_due_utc.len() == 16 {
            format!("{}:00", self.first_due_utc)
        } else {
            self.first_due_utc.clone()
        };
        let parsed = chrono::NaiveDateTime::parse_from_str(&first, "%Y-%m-%dT%H:%M:%S").ok()?;
        if parsed.format("%Y-%m-%dT%H:%M:%S").to_string() != first {
            return None;
        }
        let epoch = parsed.and_utc().timestamp();
        let interval = self.interval.parse::<i32>().ok()?;
        let vault_id = Uuid::parse_str(&self.vault_id).ok()?;
        if interval.to_string() != self.interval
            || !settings.enrolled_vault_ids.contains(&vault_id)
            || (self.enabled && epoch <= settings.observed_epoch.parse::<i64>().ok()?)
        {
            return None;
        }
        let request = BackupScheduleChangeRequest {
            request_id,
            expected_revision: settings
                .schedule
                .as_ref()
                .map_or_else(|| "0".into(), |s| s.revision.clone()),
            enabled: self.enabled,
            first_due_epoch: epoch.to_string(),
            interval_hours: interval,
            vault_id,
        };
        request.validated_numbers().ok()?;
        Some(request)
    }
}

#[cfg(test)]
mod schedule_tests {
    use super::*;
    #[test]
    fn schedule_draft_uses_utc_review_and_exact_request_identity() {
        let vault_id = Uuid::new_v4();
        let settings = BackupScheduleSettings {
            schedule: None,
            observed_epoch: "1798326000".into(),
            enrolled_vault_ids: vec![vault_id],
            capture_authorized: false,
            restore_authorized: false,
        };
        let mut draft = ScheduleDraft::from_settings(&settings);
        draft.enabled = true;
        let id = Uuid::new_v4();
        let valid = draft.reviewed_change(&settings, id).unwrap();
        assert_eq!(valid.request_id, id);
        assert_eq!(valid.first_due_epoch, "1798329600");
        assert_eq!(valid.expected_revision, "0");
        assert_eq!(ScheduleDraft::from_request(&valid), draft);
        draft.first_due_utc = "2026-02-30T12:00:00".into();
        assert!(draft.reviewed_change(&settings, id).is_none());
    }
}
