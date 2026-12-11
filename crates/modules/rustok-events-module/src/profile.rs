use serde::{Deserialize, Serialize};

/// Deployment-wide Events delivery choice, independent of tenant state.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, Eq, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum EventDeliveryProfile {
    #[default]
    Outbox,
    // Read only from a persisted historical route so it can be drained.
    #[serde(skip_deserializing)]
    OutboxIggy,
    Iggy,
}

impl EventDeliveryProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Outbox => "outbox",
            Self::OutboxIggy => "outbox_iggy",
            Self::Iggy => "iggy",
        }
    }

    pub const fn requires_iggy(self) -> bool {
        matches!(self, Self::OutboxIggy | Self::Iggy)
    }

    /// Worker availability in this binary, not a claim about configured or
    /// running infrastructure. Historical drains require explicit cutover support.
    pub const fn worker_is_compiled(self) -> bool {
        match self {
            Self::Outbox => cfg!(feature = "outbox-worker"),
            Self::Iggy => cfg!(feature = "iggy-worker"),
            Self::OutboxIggy => cfg!(feature = "profile-control"),
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "outbox" => Some(Self::Outbox),
            "iggy" => Some(Self::Iggy),
            _ => None,
        }
    }
}

impl EventDeliveryProfile {
    /// Historical combined routes are readable only from persisted state.
    pub fn parse_persisted(value: &str) -> Option<Self> {
        if value == Self::OutboxIggy.as_str() {
            Some(Self::OutboxIggy)
        } else {
            Self::parse(value)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_route_is_readable_but_not_selectable() {
        assert_eq!(
            EventDeliveryProfile::parse(" OUTBOX "),
            Some(EventDeliveryProfile::Outbox)
        );
        assert_eq!(
            EventDeliveryProfile::parse("iggy"),
            Some(EventDeliveryProfile::Iggy)
        );
        assert_eq!(EventDeliveryProfile::parse("outbox_iggy"), None);
        assert_eq!(
            EventDeliveryProfile::parse_persisted("outbox_iggy"),
            Some(EventDeliveryProfile::OutboxIggy)
        );
        assert_eq!(EventDeliveryProfile::parse_persisted("OUTBOX_IGGY"), None);
        assert_eq!(EventDeliveryProfile::parse_persisted("rabbitmq"), None);
    }
}
