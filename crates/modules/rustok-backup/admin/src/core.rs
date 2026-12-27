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
        assert_ne!(
            error_text(Some("ru"), BackupReadError::Forbidden),
            error_text(Some("ru"), BackupReadError::Unavailable)
        );
    }
}
