use crate::model::{IggyConnectorConfiguration, IggyConnectorForm, IggyConnectorUpdate};

pub const CONNECTOR_MODES: [&str; 2] = ["bundled", "external"];

pub fn is_known_mode(value: &str) -> bool {
    CONNECTOR_MODES.contains(&value)
}

#[derive(Clone, Debug, Default)]
pub struct ConnectorEdits {
    pub mode: Option<String>,
    pub addresses: Option<String>,
    pub username: Option<String>,
    pub password_resolver: Option<String>,
    pub password_key: Option<String>,
    pub tls_enabled: Option<bool>,
    pub tls_domain: Option<String>,
}

impl ConnectorEdits {
    pub fn is_ready_for_profile(&self, configuration: &IggyConnectorConfiguration) -> bool {
        let mode = self.mode.as_deref().unwrap_or(&configuration.desired_mode);
        configuration.configured
            && mode == configuration.desired_mode
            && (mode != "external" || !self.has_external_edits())
    }

    fn has_external_edits(&self) -> bool {
        self.addresses.is_some()
            || self.username.is_some()
            || self.password_resolver.is_some()
            || self.password_key.is_some()
            || self.tls_enabled.is_some()
            || self.tls_domain.is_some()
    }

    pub fn mark_saved(&mut self, mode: &str) {
        if mode == "external" {
            *self = Self::default();
        }
        self.mode = Some(mode.to_owned());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BundledState {
    Unsupported,
    Missing,
    Disabled,
    Pending,
    Enabled,
}

impl BundledState {
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Unsupported => "iggy-bundled-unsupported",
            Self::Missing => "iggy-bundled-missing",
            Self::Disabled => "iggy-bundled-disabled",
            Self::Pending => "iggy-bundled-pending",
            Self::Enabled => "iggy-bundled-enabled",
        }
    }
}

pub fn bundled_state(current: &IggyConnectorConfiguration) -> BundledState {
    if !current.bundled_supported {
        BundledState::Unsupported
    } else if !current.bundled_available {
        BundledState::Missing
    } else if current.desired_mode == "bundled" && current.restart_required {
        BundledState::Pending
    } else if current.active_mode == "bundled" {
        BundledState::Enabled
    } else {
        BundledState::Disabled
    }
}

pub fn can_enable_bundled(current: &IggyConnectorConfiguration, state: BundledState) -> bool {
    state == BundledState::Disabled
        || (state == BundledState::Enabled && current.desired_mode != "bundled")
}

pub fn readiness_key(current: &IggyConnectorConfiguration) -> &'static str {
    if !current.configured {
        "iggy-configuration-required"
    } else if current.restart_required {
        "iggy-restart-required"
    } else if current.active_mode == "inactive" {
        "iggy-inactive"
    } else {
        "iggy-ready"
    }
}

pub fn save_outcome_key(active_mode: &str, outcome: &IggyConnectorUpdate) -> &'static str {
    if outcome.restart_required {
        "iggy-saved-restart"
    } else if active_mode == "inactive" {
        "iggy-saved-inactive"
    } else {
        "iggy-saved"
    }
}

pub fn bundled_form() -> IggyConnectorForm {
    IggyConnectorForm {
        mode: "bundled".into(),
        external_addresses: Vec::new(),
        external_username: String::new(),
        password_resolver: String::new(),
        password_key: String::new(),
        tls_enabled: false,
        tls_domain: None,
    }
}

pub struct ExternalFields {
    pub addresses: String,
    pub username: String,
    pub password_resolver: String,
    pub password_key: String,
    pub tls_enabled: bool,
    pub tls_domain: String,
}

impl ExternalFields {
    pub fn into_form(self) -> IggyConnectorForm {
        IggyConnectorForm {
            mode: "external".into(),
            external_addresses: parse_addresses(&self.addresses),
            external_username: self.username,
            password_resolver: self.password_resolver,
            password_key: self.password_key,
            tls_enabled: self.tls_enabled,
            tls_domain: (!self.tls_domain.trim().is_empty()).then_some(self.tls_domain),
        }
    }
}

pub fn parse_addresses(value: &str) -> Vec<String> {
    value
        .lines()
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .filter(|address| !address.is_empty())
        .map(ToString::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_bundled_broker_stays_inactive_until_runtime_admission() {
        let mut current = IggyConnectorConfiguration {
            active_mode: "inactive".into(),
            desired_mode: "bundled".into(),
            bundled_supported: true,
            bundled_available: true,
            external_addresses: Vec::new(),
            external_username: String::new(),
            password_resolver: String::new(),
            password_key: String::new(),
            password_configured: false,
            tls_enabled: false,
            tls_domain: None,
            configured: true,
            configuration_error: None,
            restart_required: false,
        };
        assert_eq!(bundled_state(&current), BundledState::Disabled);
        assert!(can_enable_bundled(&current, BundledState::Disabled));
        assert!(ConnectorEdits::default().is_ready_for_profile(&current));
        let mut edits = ConnectorEdits {
            mode: Some("external".into()),
            addresses: Some("iggy.example.com:8090".into()),
            ..ConnectorEdits::default()
        };
        assert!(!edits.is_ready_for_profile(&current));
        current.desired_mode = "external".into();
        assert!(!edits.is_ready_for_profile(&current));
        edits.mark_saved("external");
        assert!(edits.is_ready_for_profile(&current));
        current.configured = false;
        assert!(!edits.is_ready_for_profile(&current));
        current.configured = true;
        current.desired_mode = "bundled".into();
        assert_eq!(readiness_key(&current), "iggy-inactive");
        current.active_mode = "external".into();
        current.restart_required = true;
        assert_eq!(bundled_state(&current), BundledState::Pending);
        assert_eq!(readiness_key(&current), "iggy-restart-required");
        current.active_mode = "bundled".into();
        current.restart_required = false;
        assert_eq!(bundled_state(&current), BundledState::Enabled);
        assert_eq!(readiness_key(&current), "iggy-ready");
        assert!(!can_enable_bundled(&current, BundledState::Enabled));
        current.desired_mode = "external".into();
        current.restart_required = true;
        assert_eq!(bundled_state(&current), BundledState::Enabled);
        assert!(can_enable_bundled(&current, BundledState::Enabled));
    }

    #[test]
    fn test_is_known_mode() {
        assert!(is_known_mode("bundled"));
        assert!(is_known_mode("external"));
        assert!(!is_known_mode("unknown"));
        assert!(!is_known_mode(""));
    }

    #[test]
    fn test_parse_addresses_empty_and_whitespace() {
        assert!(parse_addresses("").is_empty());
        assert!(parse_addresses("   \n  \t  \n ").is_empty());
    }

    #[test]
    fn test_parse_addresses_single_and_comma_separated() {
        let addresses = parse_addresses("127.0.0.1:8090");
        assert_eq!(addresses, vec!["127.0.0.1:8090"]);

        let addresses = parse_addresses("127.0.0.1:8090, 192.168.1.1:8090");
        assert_eq!(addresses, vec!["127.0.0.1:8090", "192.168.1.1:8090"]);
    }

    #[test]
    fn test_parse_addresses_multiline_mixed() {
        let input = "127.0.0.1:8090, 10.0.0.1:8090\n\n192.168.1.5:8090,  ";
        let addresses = parse_addresses(input);
        assert_eq!(
            addresses,
            vec!["127.0.0.1:8090", "10.0.0.1:8090", "192.168.1.5:8090"]
        );
    }
}
