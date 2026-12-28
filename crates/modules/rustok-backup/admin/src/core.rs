use crate::{
    i18n::t,
    model::{BackupArchiveSummary, BackupReadError},
};
use rustok_grid::GridColumnDef;

pub fn columns(locale: Option<&str>) -> Vec<GridColumnDef> {
    [
        ("digest", "backup-digest", "SHA-256"),
        ("registered", "backup-registered", "Registered (UTC)"),
        ("bytes", "backup-bytes", "Size (bytes)"),
        ("format", "backup-format", "Archive format"),
        ("postgres", "backup-postgres", "PostgreSQL"),
        ("modules", "backup-modules", "Modules"),
        ("objects", "backup-objects", "Storage objects"),
    ]
    .into_iter()
    .map(|(id, key, fallback)| GridColumnDef::new(id, t(locale, key, fallback)).not_sortable())
    .collect()
}

pub fn cell(row: BackupArchiveSummary, column: &str) -> String {
    match column {
        "digest" => row.archive_sha256,
        "registered" => row.registered_at,
        "bytes" => row.archive_bytes, // lossless decimal, no JS number rounding
        "format" => row.format_version.to_string(),
        "postgres" => row.postgres_major.to_string(),
        "modules" => row.module_count.to_string(),
        "objects" => row.object_count.to_string(),
        _ => String::new(),
    }
}

pub fn error_text(locale: Option<&str>, error: BackupReadError) -> String {
    match error {
        BackupReadError::Forbidden => t(
            locale,
            "backup-forbidden",
            "Host operator authority required.",
        ),
        BackupReadError::InvalidPage => t(
            locale,
            "backup-invalid",
            "Invalid catalog page. Refresh to start again.",
        ),
        BackupReadError::Unavailable => t(
            locale,
            "backup-unavailable",
            "Independent Backup control is unavailable.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_columns_and_error_states_are_localized() {
        let definitions = columns(Some("ru"));
        assert_eq!(definitions.len(), 7);
        assert_eq!(definitions[2].title, "Размер (байт)");
        let query =
            std::collections::BTreeMap::from([(ARCHIVE_QUERY_KEY.to_owned(), "a".repeat(64))]);
        assert_eq!(
            rustok_ui_core::sanitize_admin_route_query(Some("backup"), None, &query),
            query
        );
        assert!(rustok_ui_core::sanitize_admin_route_query(Some("forum"), None, &query).is_empty());
        let mut module = BackupRestoreModuleReview {
            slug: "business_plus".into(),
            source_always_on: Some(false),
            source_default_enabled: Some(true),
            source_declared_version: None,
            source_registry_version: None,
            target_always_on: None,
            target_registry_version: None,
            version_relation: BackupRestoreVersionRelation::NotComparable,
        };
        assert_eq!(
            review_cell(module.clone(), "membership", Some("ru")),
            "Отсутствует необязательный модуль"
        );
        module.source_always_on = Some(true);
        assert_eq!(
            review_cell(module, "membership", Some("ru")),
            "Отсутствует обязательный модуль"
        );
        assert_ne!(
            error_text(Some("ru"), BackupReadError::Forbidden),
            error_text(Some("ru"), BackupReadError::Unavailable)
        );
    }
}

use rustok_backup_ports::{
    BackupRestoreModuleReview, BackupRestoreReviewError, BackupRestoreVersionRelation,
};

pub fn review_columns(locale: Option<&str>) -> Vec<GridColumnDef> {
    [
        ("slug", "backup-review-module", "Module"),
        ("membership", "backup-review-membership", "Registration"),
        ("declared", "backup-review-declared", "Archived requirement"),
        (
            "source",
            "backup-review-source",
            "Archived registry version",
        ),
        ("target", "backup-review-target", "Current registry version"),
        ("relation", "backup-review-relation", "Version comparison"),
    ]
    .into_iter()
    .map(|(id, key, fallback)| GridColumnDef::new(id, t(locale, key, fallback)).not_sortable())
    .collect()
}

pub fn review_cell(row: BackupRestoreModuleReview, column: &str, locale: Option<&str>) -> String {
    let text = |key, fallback| t(locale, key, fallback);
    match column {
        "slug" => row.slug,
        "membership" => match (row.source_always_on, row.target_always_on) {
            (Some(true), None) => {
                text("backup-review-missing-required", "Missing always-on module")
            }
            (Some(false), None) => {
                text("backup-review-missing-optional", "Missing optional module")
            }
            (None, Some(_)) => text("backup-review-extra", "Additional registered module"),
            _ => text("backup-review-present", "Registered"),
        },
        "declared" => row.source_declared_version.unwrap_or_else(|| "—".into()),
        "source" => row.source_registry_version.unwrap_or_else(|| "—".into()),
        "target" => row.target_registry_version.unwrap_or_else(|| "—".into()),
        "relation" => match row.version_relation {
            BackupRestoreVersionRelation::NotComparable => {
                text("backup-review-not-comparable", "Not comparable")
            }
            BackupRestoreVersionRelation::UnknownSource => {
                text("backup-review-unknown", "Unknown archived version")
            }
            BackupRestoreVersionRelation::Equal => text("backup-review-equal", "Equal"),
            BackupRestoreVersionRelation::Different => text("backup-review-different", "Different"),
        },
        _ => String::new(),
    }
}

pub fn review_error(locale: Option<&str>, error: BackupRestoreReviewError) -> String {
    let (key, fallback) = match error {
        BackupRestoreReviewError::Forbidden => {
            ("backup-forbidden", "Host operator authority required.")
        }
        BackupRestoreReviewError::InvalidRequest => {
            ("backup-review-invalid", "Invalid archive digest.")
        }
        BackupRestoreReviewError::NotFound => {
            ("backup-review-not-found", "Exact archive not found.")
        }
        BackupRestoreReviewError::PassportRequired => (
            "backup-review-passport",
            "Verified passport missing. Re-register the exact archive.",
        ),
        BackupRestoreReviewError::Unavailable => (
            "backup-unavailable",
            "Independent Backup control is unavailable.",
        ),
    };
    t(locale, key, fallback)
}

pub const ARCHIVE_QUERY_KEY: &str = rustok_ui_core::AdminQueryKey::ArchiveSha256.as_str();
