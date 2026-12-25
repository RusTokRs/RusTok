use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RelayRetryPolicy {
    #[serde(default = "default_relay_max_attempts")]
    pub max_attempts: i32,
    #[serde(default = "default_relay_backoff_base_ms")]
    pub base_backoff_ms: u64,
    #[serde(default = "default_relay_backoff_max_ms")]
    pub max_backoff_ms: u64,
}

impl Default for RelayRetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: default_relay_max_attempts(),
            base_backoff_ms: default_relay_backoff_base_ms(),
            max_backoff_ms: default_relay_backoff_max_ms(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DlqSettings {
    #[serde(default = "default_dlq_enabled")]
    pub enabled: bool,
    #[serde(default = "default_dlq_max_attempts")]
    pub max_attempts: i32,
}

impl Default for DlqSettings {
    fn default() -> Self {
        Self {
            enabled: default_dlq_enabled(),
            max_attempts: default_dlq_max_attempts(),
        }
    }
}

fn default_relay_max_attempts() -> i32 {
    5
}

fn default_relay_backoff_base_ms() -> u64 {
    1_000
}

fn default_relay_backoff_max_ms() -> u64 {
    60_000
}

fn default_dlq_enabled() -> bool {
    true
}

fn default_dlq_max_attempts() -> i32 {
    10
}
