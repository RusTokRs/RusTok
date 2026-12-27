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
