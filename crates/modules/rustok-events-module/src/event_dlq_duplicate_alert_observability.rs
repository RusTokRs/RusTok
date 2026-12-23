//! Backend-aware, identifier-free projection owned by Events; the host only supervises its companion task.
use super::event_dlq_duplicate_alert_observer::{
    EventDlqDuplicateAlertObserverHandle, EventDlqDuplicateAlertObserverMode,
};
use rustok_iggy::{DlqDuplicateAlertLevel, DlqDuplicateAlertRuntimeSnapshot};
use rustok_telemetry::dlq_duplicate_alert_metrics::{
    self, DlqDuplicateAlertDeployment as MetricDeployment,
    DlqDuplicateAlertHealthState as MetricHealthState, DlqDuplicateAlertMetricLevel as MetricLevel,
    DlqDuplicateAlertScanMode as MetricScanMode, DlqDuplicateAlertSnapshotMetrics,
};

pub use super::event_dlq_duplicate_alert_observer::EventDlqDuplicateAlertScanMode as EventDlqDuplicateAlertObservabilityScanMode;

impl EventDlqDuplicateAlertObservabilityScanMode {
    pub const fn stable_label(self) -> &'static str {
        match self {
            Self::GlobalBudget => "global_budget",
            Self::FairWindow => "fair_window",
            Self::MovingWindow => "moving_window",
        }
    }

    const fn metric(self) -> MetricScanMode {
        match self {
            Self::GlobalBudget => MetricScanMode::GlobalBudget,
            Self::FairWindow => MetricScanMode::FairWindow,
            Self::MovingWindow => MetricScanMode::MovingWindow,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventDlqDuplicateAlertHealthState {
    Disabled,
    NotApplicable,
    Starting,
    Available,
    Unavailable,
    Stopped,
}

impl EventDlqDuplicateAlertHealthState {
    pub const fn stable_label(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::NotApplicable => "not_applicable",
            Self::Starting => "starting",
            Self::Available => "available",
            Self::Unavailable => "unavailable",
            Self::Stopped => "stopped",
        }
    }

    const fn metric(self) -> MetricHealthState {
        match self {
            Self::Disabled => MetricHealthState::Disabled,
            Self::NotApplicable => MetricHealthState::NotApplicable,
            Self::Starting => MetricHealthState::Starting,
            Self::Available => MetricHealthState::Available,
            Self::Unavailable => MetricHealthState::Unavailable,
            Self::Stopped => MetricHealthState::Stopped,
        }
    }
}

/// Identifier-free operational projection for the physical DLQ duplicate observer.
///
/// The projection excludes broker addresses, stream/topic/partition/offset coordinates,
/// identifiers, payloads or digests, credentials, thresholds, source counts, timestamps,
/// raw errors, notification routing, and destructive actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventDlqDuplicateAlertHealthSnapshot {
    mode: EventDlqDuplicateAlertObserverMode,
    scan_mode: Option<EventDlqDuplicateAlertObservabilityScanMode>,
    state: EventDlqDuplicateAlertHealthState,
    generation: Option<u64>,
    level: Option<DlqDuplicateAlertLevel>,
    physical_duplicates: bool,
    identity_conflict: bool,
    task_finished: bool,
}

impl EventDlqDuplicateAlertHealthSnapshot {
    pub const fn mode(self) -> EventDlqDuplicateAlertObserverMode {
        self.mode
    }

    pub const fn scan_mode(self) -> Option<EventDlqDuplicateAlertObservabilityScanMode> {
        self.scan_mode
    }

    pub const fn state(self) -> EventDlqDuplicateAlertHealthState {
        self.state
    }

    pub const fn generation(self) -> Option<u64> {
        self.generation
    }

    pub const fn level(self) -> Option<DlqDuplicateAlertLevel> {
        self.level
    }

    pub const fn has_physical_duplicates(self) -> bool {
        self.physical_duplicates
    }

    pub const fn has_identity_conflict(self) -> bool {
        self.identity_conflict
    }

    pub const fn task_finished(self) -> bool {
        self.task_finished
    }

    pub const fn affects_readiness(self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventDlqDuplicateAlertProjection {
    health: EventDlqDuplicateAlertHealthSnapshot,
    runtime: Option<DlqDuplicateAlertRuntimeSnapshot>,
}

impl EventDlqDuplicateAlertProjection {
    pub fn from_observer(observer: &EventDlqDuplicateAlertObserverHandle) -> Self {
        project_runtime(
            observer.mode(),
            observer.scan_mode(),
            observer.current_snapshot(),
            observer.is_finished(),
        )
    }

    pub fn unavailable() -> Self {
        project_runtime(
            EventDlqDuplicateAlertObserverMode::Unavailable,
            None,
            None,
            false,
        )
    }

    pub const fn health(self) -> EventDlqDuplicateAlertHealthSnapshot {
        self.health
    }

    pub const fn should_monitor(self) -> bool {
        matches!(
            self.health.mode,
            EventDlqDuplicateAlertObserverMode::IggyBundled
                | EventDlqDuplicateAlertObserverMode::IggyExternal
        )
    }

    pub fn stopped(self) -> Self {
        Self {
            health: EventDlqDuplicateAlertHealthSnapshot {
                state: EventDlqDuplicateAlertHealthState::Stopped,
                level: None,
                physical_duplicates: false,
                identity_conflict: false,
                task_finished: true,
                ..self.health
            },
            runtime: self.runtime,
        }
    }

    pub fn record_transition(self, previous: Option<Self>) {
        record_projection(self, previous);
    }
}

fn project_runtime(
    mode: EventDlqDuplicateAlertObserverMode,
    configured_scan: Option<EventDlqDuplicateAlertObservabilityScanMode>,
    runtime: Option<DlqDuplicateAlertRuntimeSnapshot>,
    task_finished: bool,
) -> EventDlqDuplicateAlertProjection {
    let scan_mode = matches!(
        mode,
        EventDlqDuplicateAlertObserverMode::IggyBundled
            | EventDlqDuplicateAlertObserverMode::IggyExternal
    )
    .then_some(configured_scan)
    .flatten();

    let (state, generation, level, physical_duplicates, identity_conflict) = match mode {
        EventDlqDuplicateAlertObserverMode::Disabled => (
            EventDlqDuplicateAlertHealthState::Disabled,
            None,
            None,
            false,
            false,
        ),
        EventDlqDuplicateAlertObserverMode::NotApplicableOutbox => (
            EventDlqDuplicateAlertHealthState::NotApplicable,
            None,
            None,
            false,
            false,
        ),
        EventDlqDuplicateAlertObserverMode::Unavailable => (
            EventDlqDuplicateAlertHealthState::Unavailable,
            None,
            None,
            false,
            false,
        ),
        EventDlqDuplicateAlertObserverMode::IggyBundled
        | EventDlqDuplicateAlertObserverMode::IggyExternal
            if task_finished =>
        {
            (
                EventDlqDuplicateAlertHealthState::Stopped,
                runtime.map(|snapshot| snapshot.generation()),
                None,
                false,
                false,
            )
        }
        EventDlqDuplicateAlertObserverMode::IggyBundled
        | EventDlqDuplicateAlertObserverMode::IggyExternal => match runtime {
            Some(snapshot) if snapshot.is_available() => {
                if let Some(evaluation) = snapshot.evaluation() {
                    (
                        EventDlqDuplicateAlertHealthState::Available,
                        Some(snapshot.generation()),
                        Some(evaluation.level()),
                        evaluation.has_physical_duplicates(),
                        evaluation.has_identity_conflict(),
                    )
                } else {
                    (
                        EventDlqDuplicateAlertHealthState::Unavailable,
                        Some(snapshot.generation()),
                        None,
                        false,
                        false,
                    )
                }
            }
            Some(snapshot) if snapshot.generation() == 0 => (
                EventDlqDuplicateAlertHealthState::Starting,
                Some(0),
                None,
                false,
                false,
            ),
            Some(snapshot) => (
                EventDlqDuplicateAlertHealthState::Unavailable,
                Some(snapshot.generation()),
                None,
                false,
                false,
            ),
            None => (
                EventDlqDuplicateAlertHealthState::Starting,
                None,
                None,
                false,
                false,
            ),
        },
    };

    EventDlqDuplicateAlertProjection {
        health: EventDlqDuplicateAlertHealthSnapshot {
            mode,
            scan_mode,
            state,
            generation,
            level,
            physical_duplicates,
            identity_conflict,
            task_finished,
        },
        runtime,
    }
}

fn record_projection(
    current: EventDlqDuplicateAlertProjection,
    previous: Option<EventDlqDuplicateAlertProjection>,
) {
    if previous.map(|value| value.health.state) != Some(current.health.state) {
        dlq_duplicate_alert_metrics::record_state(
            metric_deployment(current.health.mode),
            current.health.scan_mode.map_or(
                MetricScanMode::None,
                EventDlqDuplicateAlertObservabilityScanMode::metric,
            ),
            current.health.state.metric(),
        );
    }

    if current.health.state != EventDlqDuplicateAlertHealthState::Available {
        dlq_duplicate_alert_metrics::clear_evaluation_flags(
            metric_deployment(current.health.mode),
            current.health.scan_mode.map_or(
                MetricScanMode::None,
                EventDlqDuplicateAlertObservabilityScanMode::metric,
            ),
        );
    }
    let generation_changed = current.health.generation.is_some()
        && previous.and_then(|value| value.health.generation) != current.health.generation;
    if !generation_changed {
        return;
    }

    let evaluation = if current.health.state == EventDlqDuplicateAlertHealthState::Available {
        current.runtime.and_then(|snapshot| snapshot.evaluation())
    } else {
        None
    };
    dlq_duplicate_alert_metrics::record_snapshot(
        metric_deployment(current.health.mode),
        current.health.scan_mode.map_or(
            MetricScanMode::None,
            EventDlqDuplicateAlertObservabilityScanMode::metric,
        ),
        DlqDuplicateAlertSnapshotMetrics {
            available: current.health.state == EventDlqDuplicateAlertHealthState::Available,
            level: current.health.level.map_or(MetricLevel::None, metric_level),
            physical_duplicates: evaluation.is_some_and(|value| value.has_physical_duplicates()),
            identity_conflict: evaluation.is_some_and(|value| value.has_identity_conflict()),
            duplicate_messages_threshold: evaluation
                .is_some_and(|value| value.duplicate_messages_threshold_reached()),
            duplicate_groups_threshold: evaluation
                .is_some_and(|value| value.duplicate_groups_threshold_reached()),
            max_copies_threshold: evaluation
                .is_some_and(|value| value.max_copies_threshold_reached()),
        },
    );
}

const fn metric_deployment(mode: EventDlqDuplicateAlertObserverMode) -> MetricDeployment {
    match mode {
        EventDlqDuplicateAlertObserverMode::Disabled => MetricDeployment::Disabled,
        EventDlqDuplicateAlertObserverMode::Unavailable => MetricDeployment::Unavailable,
        EventDlqDuplicateAlertObserverMode::NotApplicableOutbox => MetricDeployment::Outbox,
        EventDlqDuplicateAlertObserverMode::IggyBundled => MetricDeployment::IggyBundled,
        EventDlqDuplicateAlertObserverMode::IggyExternal => MetricDeployment::IggyExternal,
    }
}

const fn metric_level(level: DlqDuplicateAlertLevel) -> MetricLevel {
    match level {
        DlqDuplicateAlertLevel::Clear => MetricLevel::Clear,
        DlqDuplicateAlertLevel::Notice => MetricLevel::Notice,
        DlqDuplicateAlertLevel::Warning => MetricLevel::Warning,
        DlqDuplicateAlertLevel::Critical => MetricLevel::Critical,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_iggy::{
        DlqDuplicateAlertPolicy, DlqDuplicateAlertRuntimePublisher, DlqDuplicateSummary,
    };
    fn policy() -> DlqDuplicateAlertPolicy {
        DlqDuplicateAlertPolicy::new(2, 4, 2, 3, 3, 5).unwrap()
    }

    #[test]
    fn health_projection_tracks_identifier_free_runtime_transitions() {
        let (mut publisher, subscriber) = DlqDuplicateAlertRuntimePublisher::new(policy());
        let starting = project_runtime(
            EventDlqDuplicateAlertObserverMode::IggyExternal,
            Some(EventDlqDuplicateAlertObservabilityScanMode::MovingWindow),
            Some(subscriber.current()),
            false,
        );
        assert_eq!(
            starting.health.state(),
            EventDlqDuplicateAlertHealthState::Starting
        );
        assert_eq!(starting.health.generation(), Some(0));
        assert!(!starting.health.affects_readiness());

        let available_runtime = publisher.publish(&DlqDuplicateSummary::default()).unwrap();
        let available = project_runtime(
            EventDlqDuplicateAlertObserverMode::IggyExternal,
            Some(EventDlqDuplicateAlertObservabilityScanMode::MovingWindow),
            Some(available_runtime),
            false,
        );
        assert_eq!(
            available.health.state(),
            EventDlqDuplicateAlertHealthState::Available
        );
        assert_eq!(
            available.health.level(),
            Some(DlqDuplicateAlertLevel::Clear)
        );

        let unavailable_runtime = publisher.mark_unavailable().unwrap();
        let unavailable = project_runtime(
            EventDlqDuplicateAlertObserverMode::IggyExternal,
            Some(EventDlqDuplicateAlertObservabilityScanMode::MovingWindow),
            Some(unavailable_runtime),
            false,
        );
        assert_eq!(
            unavailable.health.state(),
            EventDlqDuplicateAlertHealthState::Unavailable
        );
        assert_eq!(unavailable.health.generation(), Some(2));
        assert_eq!(unavailable.health.level(), None);
    }

    #[test]
    fn static_modes_have_no_scan_or_readiness_effect() {
        for (mode, state) in [
            (
                EventDlqDuplicateAlertObserverMode::Disabled,
                EventDlqDuplicateAlertHealthState::Disabled,
            ),
            (
                EventDlqDuplicateAlertObserverMode::Unavailable,
                EventDlqDuplicateAlertHealthState::Unavailable,
            ),
        ] {
            let projection = project_runtime(mode, None, None, false);
            assert_eq!(projection.health.state(), state);
            assert_eq!(projection.health.scan_mode(), None);
            assert!(!projection.health.affects_readiness());
        }
    }

    #[test]
    fn scan_mode_labels_are_bounded() {
        for (mode, label) in [
            (
                EventDlqDuplicateAlertObservabilityScanMode::GlobalBudget,
                "global_budget",
            ),
            (
                EventDlqDuplicateAlertObservabilityScanMode::FairWindow,
                "fair_window",
            ),
            (
                EventDlqDuplicateAlertObservabilityScanMode::MovingWindow,
                "moving_window",
            ),
        ] {
            assert_eq!(mode.stable_label(), label);
        }
    }

    #[test]
    fn stopped_projection_clears_alert_without_inventing_generation() {
        let (mut publisher, _subscriber) = DlqDuplicateAlertRuntimePublisher::new(policy());
        let snapshot = publisher.publish(&DlqDuplicateSummary::default()).unwrap();
        let active = project_runtime(
            EventDlqDuplicateAlertObserverMode::IggyExternal,
            Some(EventDlqDuplicateAlertObservabilityScanMode::FairWindow),
            Some(snapshot),
            false,
        );
        let stopped = active.stopped();
        assert_eq!(
            stopped.health().state(),
            EventDlqDuplicateAlertHealthState::Stopped
        );
        assert_eq!(stopped.health().generation(), active.health().generation());
        assert_eq!(stopped.health().level(), None);
        assert!(!stopped.health().has_physical_duplicates());
        assert!(!stopped.health().has_identity_conflict());
        assert!(stopped.health().task_finished());
    }
}
