use crate::model::{
    MediaImagePreview, MediaListItem, MediaTranslationPayload, MediaUsageSnapshot,
    UpsertTranslationPayload,
};
use rustok_ui_core::{normalize_ui_text, ui_busy_key, ui_busy_key_with_id};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaAdminBusyKey {
    Upload,
    Translation,
    Delete(String),
}

impl MediaAdminBusyKey {
    pub fn as_storage_key(&self) -> String {
        match self {
            Self::Upload => ui_busy_key("upload"),
            Self::Translation => ui_busy_key("translation"),
            Self::Delete(media_id) => ui_busy_key_with_id("delete", media_id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaAdminErrorMessage {
    pub message: String,
}

pub fn media_admin_context_error(
    context: &str,
    err: impl std::fmt::Display,
) -> MediaAdminErrorMessage {
    MediaAdminErrorMessage {
        message: format!("{context}: {err}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaListCardLabels {
    pub bytes_template: String,
    pub dimensions_not_available: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaListCardViewModel {
    pub original_name: String,
    pub public_url: String,
    pub mime_type: String,
    pub size_label: String,
    pub dimensions_label: String,
    pub storage_driver: String,
}

pub fn format_count_template(template: &str, count: impl std::fmt::Display) -> String {
    let count_str = count.to_string();
    template
        .replace("{ $count }", &count_str)
        .replace("{$count}", &count_str)
        .replace("{count}", &count_str)
}

pub fn media_list_card_view_model(
    item: &MediaListItem,
    labels: MediaListCardLabels,
) -> MediaListCardViewModel {
    MediaListCardViewModel {
        original_name: item.original_name.clone(),
        public_url: item.public_url.clone(),
        mime_type: item.mime_type.clone(),
        size_label: format_count_template(&labels.bytes_template, item.size),
        dimensions_label: media_dimensions_label(
            item.width,
            item.height,
            &labels.dimensions_not_available,
        ),
        storage_driver: item.storage_driver.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaUploadSuccessState {
    pub selected_media_id: String,
    pub should_refresh: bool,
}

pub fn media_upload_success_state(media_id: impl Into<String>) -> MediaUploadSuccessState {
    MediaUploadSuccessState {
        selected_media_id: media_id.into(),
        should_refresh: true,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaDetailLineViewModel {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaDetailLabels {
    pub original_name: String,
    pub id: String,
    pub mime: String,
    pub storage: String,
    pub public_url: String,
    pub size: String,
    pub created: String,
}

pub fn media_detail_lines(
    item: &MediaListItem,
    labels: MediaDetailLabels,
    bytes_template: &str,
) -> Vec<MediaDetailLineViewModel> {
    vec![
        MediaDetailLineViewModel {
            label: labels.original_name,
            value: item.original_name.clone(),
        },
        MediaDetailLineViewModel {
            label: labels.id,
            value: item.id.clone(),
        },
        MediaDetailLineViewModel {
            label: labels.mime,
            value: item.mime_type.clone(),
        },
        MediaDetailLineViewModel {
            label: labels.storage,
            value: item.storage_driver.clone(),
        },
        MediaDetailLineViewModel {
            label: labels.public_url,
            value: item.public_url.clone(),
        },
        MediaDetailLineViewModel {
            label: labels.size,
            value: format_count_template(bytes_template, item.size),
        },
        MediaDetailLineViewModel {
            label: labels.created,
            value: item.created_at.clone(),
        },
    ]
}

/// Trims user-entered optional metadata and keeps the transport payload free of
/// empty strings. This helper is framework-agnostic so future FFA adapters can
/// reuse the same form-to-command policy without depending on framework-specific signals.
pub fn non_empty_option(value: &str) -> Option<String> {
    normalize_ui_text(value)
}

/// Builds the asset dimensions label used by UI adapters. Missing partial or
/// non-positive dimensions intentionally fall back to the host-localized `not_available`
/// label instead of exposing inconsistent `width × ?` or non-positive strings.
pub fn media_dimensions_label(
    width: Option<i32>,
    height: Option<i32>,
    not_available: &str,
) -> String {
    width
        .filter(|w| *w > 0)
        .zip(height.filter(|h| *h > 0))
        .map(|(width, height)| format!("{width}×{height}"))
        .unwrap_or_else(|| not_available.to_string())
}

/// Applies the admin pagination label template to a concrete page number.
pub(crate) fn media_has_next_page(page: i32, per_page: i32, total: u64) -> bool {
    page > 0 && page < i32::MAX && per_page > 0 && (page as u64) * (per_page as u64) < total
}

/// An out-of-range request needs one fresh read of the first page.
pub(crate) fn media_page_needs_reset(page: i32, per_page: i32, total: u64) -> bool {
    page > 1 && per_page > 0 && ((page - 1) as u64) * (per_page as u64) >= total
}

pub fn page_count_label(template: &str, page: i32) -> String {
    format_count_template(template, page)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaTranslationFormState {
    pub title: String,
    pub alt_text: String,
    pub caption: String,
}

impl MediaTranslationFormState {
    pub fn empty() -> Self {
        Self {
            title: String::new(),
            alt_text: String::new(),
            caption: String::new(),
        }
    }

    pub fn from_translation(translation: &MediaTranslationPayload) -> Self {
        Self {
            title: translation.title.clone().unwrap_or_default(),
            alt_text: translation.alt_text.clone().unwrap_or_default(),
            caption: translation.caption.clone().unwrap_or_default(),
        }
    }

    pub fn to_upsert_payload(&self, locale: String) -> UpsertTranslationPayload {
        UpsertTranslationPayload {
            locale: locale.trim().to_string(),
            title: non_empty_option(&self.title),
            alt_text: non_empty_option(&self.alt_text),
            caption: non_empty_option(&self.caption),
        }
    }
}

pub fn selected_translation_form_state(
    translations: &[MediaTranslationPayload],
    selected_locale: &str,
) -> MediaTranslationFormState {
    translations
        .iter()
        .find(|item| item.locale == selected_locale)
        .map(MediaTranslationFormState::from_translation)
        .unwrap_or_else(MediaTranslationFormState::empty)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaUsageLabels {
    pub files: String,
    pub total_bytes: String,
    pub tenant: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaUsageStatCard {
    pub label: String,
    pub value: String,
}

pub fn media_usage_stat_cards(
    snapshot: MediaUsageSnapshot,
    labels: MediaUsageLabels,
) -> [MediaUsageStatCard; 3] {
    [
        MediaUsageStatCard {
            label: labels.files,
            value: snapshot.file_count.max(0).to_string(),
        },
        MediaUsageStatCard {
            label: labels.total_bytes,
            value: snapshot.total_bytes.max(0).to_string(),
        },
        MediaUsageStatCard {
            label: labels.tenant,
            value: snapshot.tenant_id,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media_item() -> MediaListItem {
        MediaListItem {
            id: "media-1".to_string(),
            tenant_id: "tenant-1".to_string(),
            uploaded_by: None,
            filename: "hero.webp".to_string(),
            original_name: "Hero.webp".to_string(),
            mime_type: "image/webp".to_string(),
            size: 2048,
            storage_driver: "s3".to_string(),
            public_url: "https://cdn.example.test/hero.webp".to_string(),
            width: Some(1200),
            height: Some(630),
            created_at: "2026-06-08T11:43:16Z".to_string(),
        }
    }

    fn translation(locale: &str, title: Option<&str>) -> MediaTranslationPayload {
        MediaTranslationPayload {
            id: format!("translation-{locale}"),
            media_id: "media-1".to_string(),
            locale: locale.to_string(),
            title: title.map(str::to_string),
            alt_text: Some(format!("alt-{locale}")),
            caption: None,
        }
    }

    #[test]
    fn busy_key_helpers_keep_transport_action_keys_stable() {
        assert_eq!(MediaAdminBusyKey::Upload.as_storage_key(), "upload");
        assert_eq!(
            MediaAdminBusyKey::Translation.as_storage_key(),
            "translation"
        );
        assert_eq!(
            MediaAdminBusyKey::Delete("media-1".to_string()).as_storage_key(),
            "delete:media-1"
        );
        assert_ne!(
            MediaAdminBusyKey::Translation.as_storage_key(),
            MediaAdminBusyKey::Upload.as_storage_key()
        );
        assert_ne!(
            MediaAdminBusyKey::Delete("media-1".to_string()).as_storage_key(),
            MediaAdminBusyKey::Delete("media-2".to_string()).as_storage_key()
        );
    }

    #[test]
    fn upload_success_state_selects_uploaded_asset_and_requests_refresh() {
        assert_eq!(
            media_upload_success_state("media-1"),
            MediaUploadSuccessState {
                selected_media_id: "media-1".to_string(),
                should_refresh: true,
            }
        );
    }

    #[test]
    fn detail_lines_preserve_admin_detail_order_and_size_format() {
        let lines = media_detail_lines(
            &media_item(),
            MediaDetailLabels {
                original_name: "Original".to_string(),
                id: "ID".to_string(),
                mime: "MIME".to_string(),
                storage: "Storage".to_string(),
                public_url: "URL".to_string(),
                size: "Size".to_string(),
                created: "Created".to_string(),
            },
            "{count} bytes",
        );

        assert_eq!(lines[0].value, "Hero.webp");
        assert_eq!(lines[5].value, "2048 bytes");
        assert_eq!(lines[6].label, "Created");
    }

    #[test]
    fn non_empty_option_trims_and_drops_empty_values() {
        assert_eq!(
            non_empty_option("  Alt text  "),
            Some("Alt text".to_string())
        );
        assert_eq!(non_empty_option("   "), None);
    }

    #[test]
    fn media_dimensions_label_requires_positive_dimensions() {
        assert_eq!(
            media_dimensions_label(Some(640), Some(480), "n/a"),
            "640×480"
        );
        assert_eq!(media_dimensions_label(Some(640), None, "n/a"), "n/a");
        assert_eq!(media_dimensions_label(None, Some(480), "n/a"), "n/a");
        assert_eq!(media_dimensions_label(Some(0), Some(480), "n/a"), "n/a");
        assert_eq!(media_dimensions_label(Some(640), Some(-10), "n/a"), "n/a");
    }

    #[test]
    fn format_count_template_handles_all_placeholder_variants() {
        assert_eq!(format_count_template("Page {count}", 3), "Page 3");
        assert_eq!(format_count_template("Page {$count}", 3), "Page 3");
        assert_eq!(format_count_template("Page { $count }", 3), "Page 3");
        assert_eq!(
            format_count_template("Страница { $count }", 5),
            "Страница 5"
        );
        assert_eq!(
            format_count_template("{ $count } bytes", 1024),
            "1024 bytes"
        );
    }

    #[test]
    fn media_pagination_stops_at_last_page_and_integer_boundary() {
        assert!(!media_has_next_page(1, 12, 0));
        assert!(!media_has_next_page(1, 12, 12));
        assert!(media_has_next_page(1, 12, 13));
        assert!(!media_has_next_page(2, 12, 13));
        assert!(!media_has_next_page(i32::MAX, 12, u64::MAX));
        assert!(!media_has_next_page(0, 12, 100));
        assert!(!media_has_next_page(1, 0, 100));
    }

    #[test]
    fn media_page_reset_respects_the_filtered_total_and_first_page() {
        assert!(!media_page_needs_reset(1, 12, 0));
        assert!(media_page_needs_reset(2, 12, 0));
        assert!(media_page_needs_reset(2, 12, 12));
        assert!(!media_page_needs_reset(2, 12, 13));
        assert!(media_page_needs_reset(i32::MAX, i32::MAX, 12));
        assert!(!media_page_needs_reset(2, 0, 0));
    }

    #[test]
    fn page_count_label_replaces_count_placeholder() {
        assert_eq!(page_count_label("Page {count}", 3), "Page 3");
        assert_eq!(page_count_label("Page { $count }", 3), "Page 3");
    }

    #[test]
    fn selected_translation_form_state_uses_matching_locale_or_empty_state() {
        let translations = vec![translation("en", Some("English")), translation("ru", None)];

        assert_eq!(
            selected_translation_form_state(&translations, "en"),
            MediaTranslationFormState {
                title: "English".to_string(),
                alt_text: "alt-en".to_string(),
                caption: String::new(),
            }
        );
        assert_eq!(
            selected_translation_form_state(&translations, "de"),
            MediaTranslationFormState::empty()
        );
    }

    #[test]
    fn translation_form_state_builds_trimmed_upsert_payload() {
        let state = MediaTranslationFormState {
            title: "  Title  ".to_string(),
            alt_text: " ".to_string(),
            caption: "Caption".to_string(),
        };

        assert_eq!(
            state.to_upsert_payload("  en-US  ".to_string()),
            UpsertTranslationPayload {
                locale: "en-US".to_string(),
                title: Some("Title".to_string()),
                alt_text: None,
                caption: Some("Caption".to_string()),
            }
        );
    }

    #[test]
    fn media_usage_stat_cards_preserve_label_order_and_clamp_negatives() {
        let cards = media_usage_stat_cards(
            MediaUsageSnapshot {
                tenant_id: "tenant-a".to_string(),
                file_count: 2,
                total_bytes: 2048,
            },
            MediaUsageLabels {
                files: "Files".to_string(),
                total_bytes: "Total".to_string(),
                tenant: "Tenant".to_string(),
            },
        );

        assert_eq!(cards[0].value, "2");
        assert_eq!(cards[1].value, "2048");
        assert_eq!(cards[2].value, "tenant-a");

        let clamped = media_usage_stat_cards(
            MediaUsageSnapshot {
                tenant_id: "tenant-b".to_string(),
                file_count: -1,
                total_bytes: -100,
            },
            MediaUsageLabels {
                files: "Files".to_string(),
                total_bytes: "Total".to_string(),
                tenant: "Tenant".to_string(),
            },
        );
        assert_eq!(clamped[0].value, "0");
        assert_eq!(clamped[1].value, "0");
    }

    #[test]
    fn list_card_view_model_formats_reusable_display_policy() {
        let vm = media_list_card_view_model(
            &media_item(),
            MediaListCardLabels {
                bytes_template: "{ $count } bytes".to_string(),
                dimensions_not_available: "n/a".to_string(),
            },
        );

        assert_eq!(vm.original_name, "Hero.webp");
        assert_eq!(vm.size_label, "2048 bytes");
        assert_eq!(vm.dimensions_label, "1200×630");
        assert_eq!(vm.storage_driver, "s3");
    }

    #[test]
    fn context_error_keeps_ui_error_prefix_policy_outside_leptos() {
        let message = media_admin_context_error("Failed to load media library", "timeout");
        assert_eq!(message.message, "Failed to load media library: timeout");
    }
}

/// Picker entries are hints, not authority to attach a Media reference.
pub(crate) fn pickable_image(item: &MediaListItem) -> bool {
    let public = item.public_url.as_str();
    if public
        .bytes()
        .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control() || byte == b'\\')
    {
        return false;
    }
    let public_address = if public.starts_with('/') {
        !public.starts_with("//")
    } else {
        (public.starts_with("https://") || public.starts_with("http://"))
            && url::Url::parse(public).is_ok_and(|url| {
                url.has_host() && url.username().is_empty() && url.password().is_none()
            })
    };
    public_address
        && uuid::Uuid::parse_str(&item.id).is_ok_and(|id| !id.is_nil())
        && item
            .mime_type
            .trim()
            .to_ascii_lowercase()
            .starts_with("image/")
}

pub(crate) fn media_image_preview(
    item: MediaListItem,
    asset: uuid::Uuid,
    tenant: uuid::Uuid,
) -> Option<MediaImagePreview> {
    if uuid::Uuid::parse_str(&item.id).ok() != Some(asset)
        || uuid::Uuid::parse_str(&item.tenant_id).ok() != Some(tenant)
        || !pickable_image(&item)
    {
        return None;
    }
    let original_name = item.original_name.trim();
    Some(MediaImagePreview {
        url: item.public_url,
        filename: if original_name.is_empty() {
            item.filename.trim().to_owned()
        } else {
            original_name.to_owned()
        },
    })
}

#[cfg(test)]
mod image_picker_tests {
    use super::*;

    #[test]
    fn picker_requires_an_image_id_and_a_public_address() {
        let mut item = MediaListItem {
            id: "00000000-0000-4000-8000-000000000001".into(),
            tenant_id: "tenant".into(),
            uploaded_by: None,
            filename: "pic.png".into(),
            original_name: "pic.png".into(),
            mime_type: "image/png".into(),
            size: 1,
            storage_driver: "local".into(),
            public_url: "/api/media/public/images/example".into(),
            width: None,
            height: None,
            created_at: String::new(),
        };
        assert!(pickable_image(&item));
        let asset = uuid::Uuid::from_u128(0x00000000000040008000000000000001);
        let tenant = uuid::Uuid::from_u128(2);
        assert!(media_image_preview(item.clone(), asset, tenant).is_none());
        item.tenant_id = tenant.to_string();
        assert!(media_image_preview(item.clone(), uuid::Uuid::from_u128(3), tenant).is_none());
        assert_eq!(
            media_image_preview(item.clone(), asset, tenant),
            Some(MediaImagePreview {
                url: item.public_url.clone(),
                filename: "pic.png".into()
            })
        );
        item.public_url = "//unexpected.example/image".into();
        assert!(!pickable_image(&item));
        item.public_url = "tenant/internal/file".into();
        assert!(!pickable_image(&item));
        item.public_url = "/api/media/public/images/example".into();
        item.mime_type = "application/pdf".into();
        assert!(!pickable_image(&item));
    }
}
