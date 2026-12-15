use rustok_newsletter_ports::NewsletterApiError;
use serde::{Deserialize, Serialize};

/// Subscriber status in the newsletter system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SubscriberStatus {
    /// Registered but email not yet confirmed.
    Pending,
    /// Email confirmed, actively receiving newsletters.
    Active,
    /// Explicitly unsubscribed.
    Unsubscribed,
    /// Bounced or suppressed by delivery system.
    Suppressed,
}

impl SubscriberStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Unsubscribed => "unsubscribed",
            Self::Suppressed => "suppressed",
        }
    }
}

impl std::fmt::Display for SubscriberStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for SubscriberStatus {
    type Err = NewsletterApiError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pending" => Ok(Self::Pending),
            "active" => Ok(Self::Active),
            "unsubscribed" => Ok(Self::Unsubscribed),
            "suppressed" => Ok(Self::Suppressed),
            other => Err(NewsletterApiError::InvalidStatus(format!(
                "unknown subscriber status: {other}"
            ))),
        }
    }
}

/// Campaign lifecycle status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CampaignStatus {
    Draft,
    Scheduled,
    Sending,
    Sent,
    Cancelled,
}

impl CampaignStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Scheduled => "scheduled",
            Self::Sending => "sending",
            Self::Sent => "sent",
            Self::Cancelled => "cancelled",
        }
    }
}

impl std::fmt::Display for CampaignStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for CampaignStatus {
    type Err = NewsletterApiError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "draft" => Ok(Self::Draft),
            "scheduled" => Ok(Self::Scheduled),
            "sending" => Ok(Self::Sending),
            "sent" => Ok(Self::Sent),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(NewsletterApiError::InvalidStatus(format!(
                "unknown campaign status: {other}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscriber_status_display_and_parse_roundtrip() {
        for status in [
            SubscriberStatus::Pending,
            SubscriberStatus::Active,
            SubscriberStatus::Unsubscribed,
            SubscriberStatus::Suppressed,
        ] {
            let str_val = status.as_str();
            assert_eq!(status.to_string(), str_val);
            let parsed: SubscriberStatus = str_val.parse().expect("valid subscriber status");
            assert_eq!(parsed, status);
        }
        assert!("invalid_status".parse::<SubscriberStatus>().is_err());
    }

    #[test]
    fn campaign_status_display_and_parse_roundtrip() {
        for status in [
            CampaignStatus::Draft,
            CampaignStatus::Scheduled,
            CampaignStatus::Sending,
            CampaignStatus::Sent,
            CampaignStatus::Cancelled,
        ] {
            let str_val = status.as_str();
            assert_eq!(status.to_string(), str_val);
            let parsed: CampaignStatus = str_val.parse().expect("valid campaign status");
            assert_eq!(parsed, status);
        }
        assert!("unknown".parse::<CampaignStatus>().is_err());
    }

    #[test]
    fn subscriber_and_campaign_status_serde_snake_case() {
        let json = serde_json::to_string(&SubscriberStatus::Active).unwrap();
        assert_eq!(json, "\"active\"");
        let deserialized: SubscriberStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, SubscriberStatus::Active);

        let json = serde_json::to_string(&CampaignStatus::Draft).unwrap();
        assert_eq!(json, "\"draft\"");
        let deserialized: CampaignStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, CampaignStatus::Draft);
    }
}
