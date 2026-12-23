//! Read-only physical DLQ observer for the historical Iggy delivery route.
use std::env;
use std::time::Duration;

use rustok_iggy::{
    DlqDuplicateAlertPolicy, DlqDuplicateAlertRuntimePublisher, DlqDuplicateAlertRuntimeSnapshot,
    DlqDuplicateAlertRuntimeSubscriber, IggyConfig, IggyDlqDuplicateAlertMovingWindowConfig,
    IggyDlqDuplicateAlertObserver, IggyMode,
};
use tokio::task::JoinHandle;

use rustok_core::{Error, Result};
use rustok_runtime::may_admit_next_worker_operation;

use crate::{EventDeliveryProfile, EventRuntime};

const ENABLE_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_ENABLED";
const POLL_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_POLL_MS";
const SCAN_MODE_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_SCAN_MODE";
const START_OFFSET_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_START_OFFSET";
const MAX_MESSAGES_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_MAX_MESSAGES";
const PER_PARTITION_MESSAGES_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_PER_PARTITION_MESSAGES";
const BATCH_SIZE_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_BATCH_SIZE";
const ROLLING_MAX_CYCLES_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_ROLLING_MAX_CYCLES";
const ROLLING_MAX_OBSERVATIONS_PER_CYCLE_ENV: &str =
    "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_ROLLING_MAX_OBSERVATIONS_PER_CYCLE";
const WARNING_MESSAGES_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_WARNING_MESSAGES";
const CRITICAL_MESSAGES_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_CRITICAL_MESSAGES";
const WARNING_GROUPS_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_WARNING_GROUPS";
const CRITICAL_GROUPS_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_CRITICAL_GROUPS";
const WARNING_MAX_COPIES_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_WARNING_MAX_COPIES";
const CRITICAL_MAX_COPIES_ENV: &str = "RUSTOK_EVENT_DLQ_DUPLICATE_ALERT_CRITICAL_MAX_COPIES";
const DEFAULT_POLL_MS: u64 = 30_000;
const MAX_POLL_MS: u64 = 300_000;
const DEFAULT_MAX_MESSAGES: u32 = 1_000;
const DEFAULT_BATCH_SIZE: u32 = 100;
const STARTUP_CONFIGURATION_INVALID: &str =
    "iggy.dlq_duplicate.alert_server_observer_configuration_invalid";
const STARTUP_RUNTIME_UNAVAILABLE: &str =
    "iggy.dlq_duplicate.alert_server_observer_runtime_unavailable";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventDlqDuplicateAlertObserverMode {
    Disabled,
    Unavailable,
    NotApplicableOutbox,
    IggyBundled,
    IggyExternal,
}

#[derive(Debug, Clone)]
enum EventDlqDuplicateAlertScanConfig {
    GlobalBudget {
        start_offset: u64,
        max_messages: u32,
        batch_size: u32,
    },
    FairWindow {
        start_offset: u64,
        per_partition_messages: u32,
        batch_size: u32,
    },
    MovingWindow {
        moving: IggyDlqDuplicateAlertMovingWindowConfig,
    },
}

impl EventDlqDuplicateAlertScanConfig {
    const fn mode(&self) -> EventDlqDuplicateAlertScanMode {
        match self {
            Self::GlobalBudget { .. } => EventDlqDuplicateAlertScanMode::GlobalBudget,
            Self::FairWindow { .. } => EventDlqDuplicateAlertScanMode::FairWindow,
            Self::MovingWindow { .. } => EventDlqDuplicateAlertScanMode::MovingWindow,
        }
    }
}

pub struct EventDlqDuplicateAlertObserverHandle {
    mode: EventDlqDuplicateAlertObserverMode,
    scan_mode: Option<EventDlqDuplicateAlertScanMode>,
    subscriber: Option<DlqDuplicateAlertRuntimeSubscriber>,
    handle: Option<JoinHandle<()>>,
}

impl EventDlqDuplicateAlertObserverHandle {
    pub const fn mode(&self) -> EventDlqDuplicateAlertObserverMode {
        self.mode
    }

    /// The validated scan mode captured when this observer started.
    pub const fn scan_mode(&self) -> Option<EventDlqDuplicateAlertScanMode> {
        self.scan_mode
    }

    pub fn current_snapshot(&self) -> Option<DlqDuplicateAlertRuntimeSnapshot> {
        self.subscriber
            .as_ref()
            .map(|subscriber| subscriber.current())
    }

    pub fn is_finished(&self) -> bool {
        self.handle.as_ref().is_some_and(JoinHandle::is_finished)
    }

    pub fn take_task(&mut self) -> Option<JoinHandle<()>> {
        self.handle.take()
    }
}

struct EventDlqDuplicateAlertObserverConfig {
    poll: Duration,
    scan: EventDlqDuplicateAlertScanConfig,
    policy: DlqDuplicateAlertPolicy,
}

/// Resolve and start the optional physical observer for the admitted delivery route.
/// The host retains the returned handle and joins its task before connector shutdown.
/// Inactive profiles never resolve the broker or read the scan configuration.
pub fn start(
    runtime: Option<&EventRuntime>,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> EventDlqDuplicateAlertObserverHandle {
    let enabled = match optional_bool_env(ENABLE_ENV, false) {
        Ok(enabled) => enabled,
        Err(_) => return record_startup_unavailable(STARTUP_CONFIGURATION_INVALID),
    };
    if !enabled {
        return inactive(EventDlqDuplicateAlertObserverMode::Disabled);
    }

    let Some(runtime) = runtime else {
        return record_startup_unavailable(STARTUP_RUNTIME_UNAVAILABLE);
    };
    start_enabled(
        runtime.delivery_profile,
        runtime.iggy_mode.as_ref(),
        || {
            runtime
                .iggy_consumer_runtime
                .as_ref()
                .map(|iggy| iggy.observer_config().clone())
        },
        stop_rx,
    )
}

fn start_enabled(
    profile: EventDeliveryProfile,
    iggy_mode: Option<&IggyMode>,
    config: impl FnOnce() -> Option<IggyConfig>,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> EventDlqDuplicateAlertObserverHandle {
    let mode = match observer_mode(profile, iggy_mode) {
        Ok(mode) => mode,
        Err(_) => return record_startup_unavailable(STARTUP_CONFIGURATION_INVALID),
    };
    if matches!(
        mode,
        EventDlqDuplicateAlertObserverMode::Disabled
            | EventDlqDuplicateAlertObserverMode::NotApplicableOutbox
    ) {
        tracing::info!(
            delivery_profile = profile.as_str(),
            "Physical DLQ duplicate alert observer is not applicable to the active event delivery profile"
        );
        return inactive(mode);
    }

    let Some(iggy_config) = config() else {
        return record_startup_unavailable(STARTUP_RUNTIME_UNAVAILABLE);
    };
    let config = match EventDlqDuplicateAlertObserverConfig::from_env(&iggy_config) {
        Ok(config) => config,
        Err(_) => return record_startup_unavailable(STARTUP_CONFIGURATION_INVALID),
    };

    let scan_mode = config.scan.mode();
    let (publisher, subscriber) = DlqDuplicateAlertRuntimePublisher::new(config.policy);
    let handle = tokio::spawn(observer_loop(iggy_config, config, publisher, stop_rx));
    tracing::info!(
        mode = ?mode,
        "Starting mode-aware physical DLQ duplicate alert observer"
    );
    EventDlqDuplicateAlertObserverHandle {
        mode,
        scan_mode: Some(scan_mode),
        subscriber: Some(subscriber),
        handle: Some(handle),
    }
}

fn inactive(mode: EventDlqDuplicateAlertObserverMode) -> EventDlqDuplicateAlertObserverHandle {
    EventDlqDuplicateAlertObserverHandle {
        mode,
        scan_mode: None,
        subscriber: None,
        handle: None,
    }
}

fn record_startup_unavailable(error_code: &'static str) -> EventDlqDuplicateAlertObserverHandle {
    tracing::warn!(
        error_code,
        "Physical DLQ duplicate alert observer startup is unavailable; event delivery remains active"
    );
    inactive(EventDlqDuplicateAlertObserverMode::Unavailable)
}

async fn observer_loop(
    iggy_config: rustok_iggy::IggyConfig,
    config: EventDlqDuplicateAlertObserverConfig,
    mut publisher: DlqDuplicateAlertRuntimePublisher,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    // Scanning is read-only and its moving-window progress is process-local.
    // A stop may cancel connection or polling without acknowledging messages
    // or losing durable cursor state. Keep the publisher outside the cancelled
    // future so every graceful exit clears the last available evaluation.
    if may_admit_next_worker_operation(&stop_rx) {
        let mut stop = stop_rx.clone();
        tokio::select! {
            biased;
            _ = stop.changed() => {}
            _ = observer_poll_loop(iggy_config, config, &mut publisher, stop_rx) => {}
        }
    }
    if let Err(error) = publisher.mark_unavailable() {
        tracing::warn!(
            error_code = error.stable_code(),
            "Failed to mark DLQ duplicate alert observer unavailable on exit"
        );
    }
}

async fn observer_poll_loop(
    iggy_config: rustok_iggy::IggyConfig,
    config: EventDlqDuplicateAlertObserverConfig,
    publisher: &mut DlqDuplicateAlertRuntimePublisher,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    let mut observer = None;
    loop {
        if *stop_rx.borrow() {
            return;
        }

        if observer.is_none() {
            let connection = match &config.scan {
                EventDlqDuplicateAlertScanConfig::GlobalBudget {
                    start_offset,
                    max_messages,
                    batch_size,
                } => {
                    IggyDlqDuplicateAlertObserver::connect(
                        &iggy_config,
                        *start_offset,
                        *max_messages,
                        *batch_size,
                    )
                    .await
                }
                EventDlqDuplicateAlertScanConfig::FairWindow {
                    start_offset,
                    per_partition_messages,
                    batch_size,
                } => {
                    IggyDlqDuplicateAlertObserver::connect_fair_window(
                        &iggy_config,
                        *start_offset,
                        *per_partition_messages,
                        *batch_size,
                    )
                    .await
                }
                EventDlqDuplicateAlertScanConfig::MovingWindow { moving } => {
                    IggyDlqDuplicateAlertObserver::connect_moving_window(
                        &iggy_config,
                        moving.clone(),
                    )
                    .await
                }
            };
            match connection {
                Ok(connected) => observer = Some(connected),
                Err(error) => {
                    if let Err(unavail_err) = publisher.mark_unavailable() {
                        tracing::warn!(error = %unavail_err, "Failed to mark DLQ duplicate observer unavailable on connect failure");
                    }
                    tracing::warn!(
                        error_code = error.stable_code(),
                        "Physical DLQ duplicate observer could not connect; event delivery remains active"
                    );
                }
            }
        }

        if *stop_rx.borrow() {
            return;
        }
        if let Some(mut connected) = observer.take() {
            let summary = connected.summarize().await;
            if *stop_rx.borrow() {
                return;
            }
            match summary {
                Ok(summary) => {
                    match publisher.publish(&summary) {
                        Ok(snapshot) => record_snapshot(snapshot),
                        Err(error) => {
                            tracing::warn!(
                                error_code = error.stable_code(),
                                "Physical DLQ duplicate alert runtime stopped publishing"
                            );
                            return;
                        }
                    }
                    observer = Some(connected);
                }
                Err(error) => {
                    let preserve_state = connected.preserves_process_local_state_after_scan_error();
                    if let Err(unavail_err) = publisher.mark_unavailable() {
                        tracing::warn!(error = %unavail_err, "Failed to mark DLQ duplicate observer unavailable on scan error");
                    }
                    tracing::warn!(
                        error_code = error.stable_code(),
                        preserves_process_local_state = preserve_state,
                        "Physical DLQ duplicate scan failed; retry remains isolated from event delivery"
                    );
                    if preserve_state {
                        observer = Some(connected);
                    }
                }
            }
        }

        tokio::time::sleep(config.poll).await;
    }
}

fn record_snapshot(snapshot: DlqDuplicateAlertRuntimeSnapshot) {
    let Some(evaluation) = snapshot.evaluation() else {
        return;
    };
    tracing::debug!(
        generation = snapshot.generation(),
        level = evaluation.level().stable_code(),
        physical_duplicates = evaluation.has_physical_duplicates(),
        identity_conflict = evaluation.has_identity_conflict(),
        duplicate_messages_threshold_reached = evaluation.duplicate_messages_threshold_reached(),
        duplicate_groups_threshold_reached = evaluation.duplicate_groups_threshold_reached(),
        max_copies_threshold_reached = evaluation.max_copies_threshold_reached(),
        "Recorded identifier-free physical DLQ duplicate alert snapshot"
    );
}

impl EventDlqDuplicateAlertObserverConfig {
    fn from_env(iggy_config: &rustok_iggy::IggyConfig) -> Result<Self> {
        let poll_ms = optional_u64_env(POLL_ENV, DEFAULT_POLL_MS)?;
        if poll_ms == 0 || poll_ms > MAX_POLL_MS {
            return Err(Error::Validation(format!(
                "{POLL_ENV} must be between 1 and {MAX_POLL_MS}"
            )));
        }

        let scan = match optional_scan_mode_env()? {
            EventDlqDuplicateAlertScanMode::GlobalBudget => {
                EventDlqDuplicateAlertScanConfig::GlobalBudget {
                    start_offset: optional_u64_env(START_OFFSET_ENV, 0)?,
                    max_messages: optional_u32_env(MAX_MESSAGES_ENV, DEFAULT_MAX_MESSAGES)?,
                    batch_size: optional_u32_env(BATCH_SIZE_ENV, DEFAULT_BATCH_SIZE)?,
                }
            }
            EventDlqDuplicateAlertScanMode::FairWindow => {
                let per_partition_messages = required_u32_env(PER_PARTITION_MESSAGES_ENV)?;
                EventDlqDuplicateAlertScanConfig::FairWindow {
                    start_offset: optional_u64_env(START_OFFSET_ENV, 0)?,
                    per_partition_messages,
                    batch_size: optional_u32_env(
                        BATCH_SIZE_ENV,
                        DEFAULT_BATCH_SIZE.min(per_partition_messages),
                    )?,
                }
            }
            EventDlqDuplicateAlertScanMode::MovingWindow => moving_window_scan_config(
                iggy_config,
                required_u64_env(START_OFFSET_ENV)?,
                required_u32_env(PER_PARTITION_MESSAGES_ENV)?,
                required_u32_env(BATCH_SIZE_ENV)?,
                required_u32_env(ROLLING_MAX_CYCLES_ENV)?,
                required_u32_env(ROLLING_MAX_OBSERVATIONS_PER_CYCLE_ENV)?,
            )?,
        };

        let policy = DlqDuplicateAlertPolicy::new(
            required_u64_env(WARNING_MESSAGES_ENV)?,
            required_u64_env(CRITICAL_MESSAGES_ENV)?,
            required_u64_env(WARNING_GROUPS_ENV)?,
            required_u64_env(CRITICAL_GROUPS_ENV)?,
            required_u64_env(WARNING_MAX_COPIES_ENV)?,
            required_u64_env(CRITICAL_MAX_COPIES_ENV)?,
        )
        .map_err(|error| Error::Validation(error.stable_code().to_string()))?;

        Ok(Self {
            poll: Duration::from_millis(poll_ms),
            scan,
            policy,
        })
    }
}

fn moving_window_scan_config(
    iggy_config: &rustok_iggy::IggyConfig,
    initial_offset: u64,
    per_partition_messages: u32,
    batch_size: u32,
    rolling_max_cycles: u32,
    rolling_max_observations_per_cycle: u32,
) -> Result<EventDlqDuplicateAlertScanConfig> {
    let moving = IggyDlqDuplicateAlertMovingWindowConfig::new(
        iggy_config,
        initial_offset,
        per_partition_messages,
        batch_size,
        rolling_max_cycles,
        rolling_max_observations_per_cycle,
    )
    .map_err(|error| Error::Validation(error.stable_code().to_string()))?;
    Ok(EventDlqDuplicateAlertScanConfig::MovingWindow { moving })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventDlqDuplicateAlertScanMode {
    GlobalBudget,
    FairWindow,
    MovingWindow,
}

fn optional_scan_mode_env() -> Result<EventDlqDuplicateAlertScanMode> {
    match env::var(SCAN_MODE_ENV) {
        Ok(value) => parse_scan_mode(&value).map_err(Error::Validation),
        Err(env::VarError::NotPresent) => Ok(EventDlqDuplicateAlertScanMode::GlobalBudget),
        Err(error) => Err(Error::Validation(format!(
            "failed to read {SCAN_MODE_ENV}: {error}"
        ))),
    }
}

fn parse_scan_mode(value: &str) -> std::result::Result<EventDlqDuplicateAlertScanMode, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "global" | "global_budget" => Ok(EventDlqDuplicateAlertScanMode::GlobalBudget),
        "fair" | "fair_window" => Ok(EventDlqDuplicateAlertScanMode::FairWindow),
        "moving" | "moving_window" => Ok(EventDlqDuplicateAlertScanMode::MovingWindow),
        _ => Err(format!(
            "{SCAN_MODE_ENV} must be global_budget, fair_window, or moving_window"
        )),
    }
}

fn observer_mode(
    profile: EventDeliveryProfile,
    iggy_mode: Option<&IggyMode>,
) -> Result<EventDlqDuplicateAlertObserverMode> {
    match profile {
        EventDeliveryProfile::Outbox => Ok(EventDlqDuplicateAlertObserverMode::NotApplicableOutbox),
        EventDeliveryProfile::Iggy => Ok(EventDlqDuplicateAlertObserverMode::Disabled),
        EventDeliveryProfile::OutboxIggy => match iggy_mode {
            Some(IggyMode::Bundled) => Ok(EventDlqDuplicateAlertObserverMode::IggyBundled),
            Some(IggyMode::External) => Ok(EventDlqDuplicateAlertObserverMode::IggyExternal),
            None => Err(Error::Validation(
                "outbox_iggy runtime is missing its active Iggy mode".to_string(),
            )),
        },
    }
}

fn optional_bool_env(name: &str, default: bool) -> Result<bool> {
    match env::var(name) {
        Ok(value) => parse_bool(name, &value).map_err(Error::Validation),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(Error::Validation(format!("failed to read {name}: {error}"))),
    }
}

fn parse_bool(name: &str, value: &str) -> std::result::Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(format!("{name} must be a boolean")),
    }
}

fn optional_u64_env(name: &str, default: u64) -> Result<u64> {
    match env::var(name) {
        Ok(value) => value
            .parse::<u64>()
            .map_err(|error| Error::Validation(format!("{name} is invalid: {error}"))),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(Error::Validation(format!("failed to read {name}: {error}"))),
    }
}

fn optional_u32_env(name: &str, default: u32) -> Result<u32> {
    let value = optional_u64_env(name, u64::from(default))?;
    u32::try_from(value).map_err(|_| Error::Validation(format!("{name} exceeds u32")))
}

fn required_u32_env(name: &str) -> Result<u32> {
    let value = required_u64_env(name)?;
    u32::try_from(value).map_err(|_| Error::Validation(format!("{name} exceeds u32")))
}

fn required_u64_env(name: &str) -> Result<u64> {
    match env::var(name) {
        Ok(value) => value
            .parse::<u64>()
            .map_err(|error| Error::Validation(format!("{name} is invalid: {error}"))),
        Err(env::VarError::NotPresent) => Err(Error::Validation(format!(
            "{name} is required when {ENABLE_ENV}=true"
        ))),
        Err(error) => Err(Error::Validation(format!("failed to read {name}: {error}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_event_delivery_profile_has_an_explicit_observer_mode() {
        assert_eq!(
            observer_mode(EventDeliveryProfile::Outbox, None).unwrap(),
            EventDlqDuplicateAlertObserverMode::NotApplicableOutbox
        );
        assert_eq!(
            observer_mode(EventDeliveryProfile::OutboxIggy, Some(&IggyMode::Bundled)).unwrap(),
            EventDlqDuplicateAlertObserverMode::IggyBundled
        );
        assert_eq!(
            observer_mode(EventDeliveryProfile::OutboxIggy, Some(&IggyMode::External)).unwrap(),
            EventDlqDuplicateAlertObserverMode::IggyExternal
        );
        assert!(observer_mode(EventDeliveryProfile::OutboxIggy, None).is_err());
        assert_eq!(
            observer_mode(EventDeliveryProfile::Iggy, Some(&IggyMode::External)).unwrap(),
            EventDlqDuplicateAlertObserverMode::Disabled,
        );
    }

    #[tokio::test]
    async fn exited_dlq_scan_task_retains_original_join_handle() {
        let task = tokio::spawn(async {});
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
        let mut handle = EventDlqDuplicateAlertObserverHandle {
            mode: EventDlqDuplicateAlertObserverMode::IggyExternal,
            scan_mode: Some(EventDlqDuplicateAlertScanMode::FairWindow),
            subscriber: None,
            handle: Some(task),
        };
        assert!(handle.is_finished());
        assert_eq!(
            handle.scan_mode(),
            Some(EventDlqDuplicateAlertScanMode::FairWindow)
        );
        let projection = crate::event_dlq_duplicate_alert_observability::EventDlqDuplicateAlertProjection::from_observer(&handle);
        assert_eq!(projection.health().scan_mode(), handle.scan_mode());
        handle
            .take_task()
            .expect("retain the completed task for shutdown")
            .await
            .unwrap();
        assert!(handle.take_task().is_none());
    }

    #[test]
    fn inactive_profiles_never_resolve_the_broker() {
        let (_stop, receiver) = tokio::sync::watch::channel(false);
        for (profile, expected) in [
            (
                EventDeliveryProfile::Outbox,
                EventDlqDuplicateAlertObserverMode::NotApplicableOutbox,
            ),
            (
                EventDeliveryProfile::Iggy,
                EventDlqDuplicateAlertObserverMode::Disabled,
            ),
        ] {
            let mut handle = start_enabled(
                profile,
                Some(&IggyMode::External),
                || panic!("inactive profile must not resolve Iggy"),
                receiver.clone(),
            );
            assert_eq!(handle.mode(), expected);
            assert!(handle.current_snapshot().is_none());
            assert!(handle.take_task().is_none());
        }
    }

    #[tokio::test]
    async fn stopped_observer_clears_the_last_available_snapshot() {
        let config = EventDlqDuplicateAlertObserverConfig {
            poll: Duration::from_secs(30),
            scan: EventDlqDuplicateAlertScanConfig::GlobalBudget {
                start_offset: 0,
                max_messages: 100,
                batch_size: 10,
            },
            policy: DlqDuplicateAlertPolicy::new(2, 4, 2, 3, 3, 5).unwrap(),
        };
        let (mut publisher, subscriber) = DlqDuplicateAlertRuntimePublisher::new(
            DlqDuplicateAlertPolicy::new(2, 4, 2, 3, 3, 5).unwrap(),
        );
        let summary = rustok_iggy::summarize_dlq_duplicates([]).unwrap();
        let previous = publisher.publish(&summary).unwrap();
        assert!(previous.is_available());

        let (_stop, receiver) = tokio::sync::watch::channel(true);
        tokio::time::timeout(
            Duration::from_secs(1),
            observer_loop(
                rustok_iggy::IggyConfig::default(),
                config,
                publisher,
                receiver,
            ),
        )
        .await
        .expect("stopped observer exits without broker access");

        let final_snapshot = subscriber.current();
        assert_eq!(final_snapshot.generation(), previous.generation() + 1);
        assert!(!final_snapshot.is_available());
        assert_eq!(final_snapshot.evaluation(), None);
    }

    #[test]
    fn startup_unavailable_state_has_no_task_or_snapshot() {
        let handle = EventDlqDuplicateAlertObserverHandle {
            mode: EventDlqDuplicateAlertObserverMode::Unavailable,
            scan_mode: None,
            subscriber: None,
            handle: None,
        };
        assert_eq!(
            handle.mode(),
            EventDlqDuplicateAlertObserverMode::Unavailable
        );
        assert_eq!(handle.current_snapshot(), None);
        assert_eq!(handle.scan_mode(), None);
        assert!(!handle.is_finished());
    }

    #[test]
    fn scan_mode_parser_preserves_global_default_and_explicit_opt_in_modes() {
        assert_eq!(
            parse_scan_mode("global_budget").unwrap(),
            EventDlqDuplicateAlertScanMode::GlobalBudget
        );
        assert_eq!(
            parse_scan_mode("fair_window").unwrap(),
            EventDlqDuplicateAlertScanMode::FairWindow
        );
        assert_eq!(
            parse_scan_mode("moving_window").unwrap(),
            EventDlqDuplicateAlertScanMode::MovingWindow
        );
        assert!(parse_scan_mode("moving_cursor").is_err());
    }

    #[test]
    fn moving_window_configuration_is_explicit_and_fail_closed() {
        let mut iggy_config = rustok_iggy::IggyConfig::default();
        iggy_config.topology.domain_partitions = 2;
        assert!(moving_window_scan_config(&iggy_config, 10, 2, 1, 3, 3).is_err());
        let valid = moving_window_scan_config(&iggy_config, 10, 2, 1, 3, 4).unwrap();
        let EventDlqDuplicateAlertScanConfig::MovingWindow { moving } = valid else {
            panic!("expected moving-window configuration");
        };
        assert_eq!(moving.partition_count(), 2);
        assert_eq!(moving.total_message_budget(), 4);
        assert!(!moving.progress_persisted());
        assert!(moving.restart_resets_to_initial_offset());
    }

    #[test]
    fn boolean_parser_is_bounded() {
        assert_eq!(parse_bool("FLAG", "true"), Ok(true));
        assert_eq!(parse_bool("FLAG", "off"), Ok(false));
        assert!(parse_bool("FLAG", "sometimes").is_err());
    }
}
