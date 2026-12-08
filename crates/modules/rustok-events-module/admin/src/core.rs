use crate::i18n;
use crate::model::EventDeliveryConfiguration;

pub const PROFILE_OUTBOX: &str = "outbox";
pub const PROFILE_IGGY: &str = "iggy";
pub const PROFILE_OUTBOX_IGGY: &str = "outbox_iggy";

pub const KNOWN_PROFILES: [&str; 2] = [PROFILE_OUTBOX, PROFILE_IGGY];

pub fn is_known_profile(value: &str) -> bool {
    KNOWN_PROFILES.contains(&value)
}

pub fn can_save_profile(
    profile: &str,
    configuration: &EventDeliveryConfiguration,
    iggy_ready: bool,
) -> bool {
    match profile {
        PROFILE_OUTBOX => true,
        PROFILE_IGGY => configuration.iggy_journal_ready && iggy_ready,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventDeliverySummaryViewModel {
    pub active_profile: String,
    pub desired_profile: String,
    pub connector_status: String,
    pub route_status: String,
}

impl EventDeliverySummaryViewModel {
    pub fn from_configuration(
        config: &EventDeliveryConfiguration,
        labels: &EventsAdminLabels,
    ) -> Self {
        Self {
            active_profile: labels.profile_label(&config.active_profile).to_owned(),
            route_status: match config.active_route_ready {
                Some(true) => &labels.route_ready,
                Some(false) => &labels.route_unavailable,
                None => &labels.route_not_started,
            }
            .clone(),
            desired_profile: labels.profile_label(&config.desired_profile).to_owned(),
            connector_status: labels
                .format_connector_status(&config.iggy_mode, config.iggy_configured),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EventsAdminLabels {
    pub title: String,
    pub subtitle: String,
    pub profile_outbox: String,
    pub profile_outbox_description: String,
    pub profile_iggy: String,
    pub profile_iggy_description: String,
    pub profile_outbox_iggy: String,
    pub profile_outbox_iggy_description: String,
    pub active_profile: String,
    pub desired_profile: String,
    pub iggy_connector: String,
    pub active_route: String,
    pub route_ready: String,
    pub route_unavailable: String,
    pub route_not_started: String,
    pub iggy_ready: String,
    pub iggy_config_required: String,
    pub save_profile: String,
    pub saving: String,
    pub saved_restart_required: String,
    pub saved_already_active: String,
    pub iggy_configuration_required: String,
    pub iggy_journal_required: String,
    pub reverse_cutover_required: String,
}

impl EventsAdminLabels {
    pub fn resolve(locale: Option<&str>) -> Self {
        Self {
            title: i18n::t(locale, "events-title", "Events"),
            subtitle: i18n::t(
                locale,
                "events-subtitle",
                "Choose a delivery profile for the server. Saved changes apply after a controlled restart.",
            ),
            profile_outbox: i18n::t(locale, "events-profile-outbox", "Outbox"),
            profile_outbox_description: i18n::t(
                locale,
                "events-profile-outbox-description",
                "Events → Outbox → local handlers",
            ),
            profile_iggy: i18n::t(locale, "events-profile-iggy", "Iggy"),
            profile_iggy_description: i18n::t(
                locale,
                "events-profile-iggy-description",
                "Events → PostgreSQL event journal → Iggy → consumers",
            ),
            profile_outbox_iggy: i18n::t(locale, "events-profile-outbox-iggy", "Outbox → Iggy"),
            profile_outbox_iggy_description: i18n::t(
                locale,
                "events-profile-outbox-iggy-description",
                "Events → Outbox → Iggy → consumers",
            ),
            active_profile: i18n::t(locale, "events-active-profile", "Active profile"),
            desired_profile: i18n::t(locale, "events-desired-profile", "Desired profile"),
            iggy_connector: i18n::t(locale, "events-iggy-connector", "Iggy connector"),
            active_route: i18n::t(locale, "events-active-route", "Delivery route"),
            route_ready: i18n::t(locale, "events-route-ready", "Ready"),
            route_unavailable: i18n::t(locale, "events-route-unavailable", "Unavailable"),
            route_not_started: i18n::t(
                locale,
                "events-route-not-started",
                "Not initialized on this host",
            ),
            iggy_ready: i18n::t(locale, "events-iggy-ready", "ready"),
            iggy_config_required: i18n::t(
                locale,
                "events-iggy-config-required",
                "configuration required",
            ),
            save_profile: i18n::t(locale, "events-save-profile", "Save profile"),
            saving: i18n::t(locale, "events-saving", "Saving..."),
            saved_restart_required: i18n::t(
                locale,
                "events-saved-restart-required",
                "Saved. Restart the server to activate this profile.",
            ),
            saved_already_active: i18n::t(
                locale,
                "events-saved-already-active",
                "Saved. This profile is already active.",
            ),
            iggy_configuration_required: i18n::t(
                locale,
                "events-iggy-configuration-required",
                "Enable bundled Iggy or check and save the external connection before saving this delivery profile.",
            ),
            iggy_journal_required: i18n::t(
                locale,
                "events-iggy-journal-required",
                "Configure the PostgreSQL event journal and initialize its checkpoint to save this profile.",
            ),
            reverse_cutover_required: i18n::t(
                locale,
                "events-reverse-cutover-required",
                "Pause Iggy writes and finish delivery before saving Outbox.",
            ),
        }
    }

    pub fn profile_label<'a>(&'a self, profile_id: &'a str) -> &'a str {
        match profile_id {
            PROFILE_OUTBOX => &self.profile_outbox,
            PROFILE_IGGY => &self.profile_iggy,
            PROFILE_OUTBOX_IGGY => &self.profile_outbox_iggy,
            _ => profile_id,
        }
    }

    pub fn profile_description(&self, profile_id: &str) -> &str {
        match profile_id {
            PROFILE_OUTBOX => &self.profile_outbox_description,
            PROFILE_IGGY => &self.profile_iggy_description,
            PROFILE_OUTBOX_IGGY => &self.profile_outbox_iggy_description,
            _ => "",
        }
    }

    pub fn format_connector_status(&self, mode: &str, is_configured: bool) -> String {
        let state = if is_configured {
            &self.iggy_ready
        } else {
            &self.iggy_config_required
        };
        format!("{mode} ({state})")
    }

    pub fn format_save_outcome(&self, restart_required: bool) -> &str {
        if restart_required {
            &self.saved_restart_required
        } else {
            &self.saved_already_active
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_known_and_unknown_profiles() {
        assert!(is_known_profile(PROFILE_OUTBOX));
        assert!(is_known_profile(PROFILE_IGGY));
        assert!(!is_known_profile(PROFILE_OUTBOX_IGGY));
        assert!(!is_known_profile("direct"));
        assert!(!is_known_profile("kafka"));
        assert!(!is_known_profile(""));
    }

    #[test]
    fn saving_the_iggy_profile_requires_the_connector_and_journal() {
        let mut config = EventDeliveryConfiguration {
            active_profile: PROFILE_OUTBOX.to_string(),
            desired_profile: PROFILE_IGGY.to_string(),
            iggy_mode: "external".to_string(),
            iggy_configured: true,
            iggy_journal_ready: false,
            active_route_ready: None,
            restart_required: true,
        };
        assert!(can_save_profile(PROFILE_OUTBOX, &config, false));
        assert!(!can_save_profile(PROFILE_IGGY, &config, true));
        config.iggy_journal_ready = true;
        assert!(!can_save_profile(PROFILE_IGGY, &config, false));
        assert!(can_save_profile(PROFILE_IGGY, &config, true));
        assert!(!can_save_profile(PROFILE_OUTBOX_IGGY, &config, true));
        config.active_profile = PROFILE_IGGY.to_string();
        assert!(can_save_profile(PROFILE_OUTBOX, &config, true));
    }

    #[test]
    fn test_summary_view_model_from_configuration() {
        let config = EventDeliveryConfiguration {
            active_profile: "outbox".to_string(),
            desired_profile: "outbox_iggy".to_string(),
            iggy_mode: "external".to_string(),
            iggy_configured: true,
            iggy_journal_ready: false,
            active_route_ready: None,
            restart_required: true,
        };
        let labels = EventsAdminLabels::resolve(Some("en"));
        let vm = EventDeliverySummaryViewModel::from_configuration(&config, &labels);
        assert_eq!(vm.active_profile, "Outbox");
        assert_eq!(vm.desired_profile, "Outbox → Iggy");
        assert_eq!(vm.connector_status, "external (ready)");
        assert_eq!(vm.route_status, "Not initialized on this host");

        let iggy = EventDeliveryConfiguration {
            active_profile: PROFILE_IGGY.to_string(),
            active_route_ready: Some(false),
            ..config
        };
        let vm = EventDeliverySummaryViewModel::from_configuration(&iggy, &labels);
        assert_eq!(vm.active_profile, "Iggy");
        assert_eq!(vm.route_status, "Unavailable");
    }

    #[test]
    fn test_labels_resolution() {
        let labels_en = EventsAdminLabels::resolve(Some("en"));
        assert_eq!(labels_en.title, "Events");
        assert_eq!(labels_en.save_profile, "Save profile");
        assert_eq!(labels_en.profile_label(PROFILE_OUTBOX), "Outbox");
        assert_eq!(labels_en.profile_label(PROFILE_IGGY), "Iggy");
        assert_eq!(
            labels_en.profile_description(PROFILE_OUTBOX),
            "Events → Outbox → local handlers"
        );
        assert_eq!(
            labels_en.profile_description(PROFILE_OUTBOX_IGGY),
            "Events → Outbox → Iggy → consumers"
        );
        assert_eq!(
            labels_en.format_connector_status("bundled", true),
            "bundled (ready)"
        );
        assert_eq!(
            labels_en.format_save_outcome(true),
            "Saved. Restart the server to activate this profile."
        );
        assert_eq!(
            labels_en.format_save_outcome(false),
            "Saved. This profile is already active."
        );

        let labels_ru = EventsAdminLabels::resolve(Some("ru"));
        assert_eq!(labels_ru.title, "События");
        assert_eq!(labels_ru.save_profile, "Сохранить профиль");
        assert_eq!(labels_ru.profile_label(PROFILE_OUTBOX), "Outbox");
        assert_eq!(
            labels_ru.format_connector_status("bundled", true),
            "bundled (готов)"
        );
        assert_eq!(
            labels_ru.format_save_outcome(true),
            "Сохранено. Перезапустите сервер для активации профиля."
        );
        assert_eq!(
            labels_ru.format_save_outcome(false),
            "Сохранено. Этот профиль уже активен."
        );

        let labels_default = EventsAdminLabels::resolve(None);
        assert_eq!(labels_default.title, "Events");
    }
}
