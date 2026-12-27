use crate::domain::{
    AssignModerationCaseCommand, DecideModerationCaseCommand, ModerationApplicationRecoveryRecord,
    ModerationCaseRecord, ModerationDecisionRecord, ModerationQueueFilter, ModerationReportRecord,
    OpenModerationCaseCommand, ReconcileLegacyModerationApplicationCommand,
    RequeueModerationApplicationCommand, SubmitModerationReportCommand,
};
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

#[async_trait]
pub trait ModerationCommandPort: Send + Sync {
    async fn submit_report(
        &self,
        context: PortContext,
        command: SubmitModerationReportCommand,
    ) -> Result<ModerationReportRecord, PortError>;

    async fn open_case(
        &self,
        context: PortContext,
        command: OpenModerationCaseCommand,
    ) -> Result<ModerationCaseRecord, PortError>;

    async fn assign_case(
        &self,
        context: PortContext,
        command: AssignModerationCaseCommand,
    ) -> Result<ModerationCaseRecord, PortError>;

    async fn decide_case(
        &self,
        context: PortContext,
        command: DecideModerationCaseCommand,
    ) -> Result<ModerationDecisionRecord, PortError>;
}

/// Administrative recovery boundary for already-terminal moderation applications.
///
/// These operations are intentionally separate from ordinary moderation commands. A caller
/// must carry the dedicated `moderation_cases:override` permission (or
/// `moderation_cases:manage`) in its trusted `PortContext` claim snapshot before the owner
/// command is entered. The owner still enforces human-user identity, replay safety, expected
/// case revision and terminal-state invariants.
#[async_trait]
pub trait ModerationRecoveryCommandPort: Send + Sync {
    async fn requeue_application(
        &self,
        context: PortContext,
        command: RequeueModerationApplicationCommand,
    ) -> Result<ModerationApplicationRecoveryRecord, PortError>;

    async fn reconcile_legacy_application(
        &self,
        context: PortContext,
        command: ReconcileLegacyModerationApplicationCommand,
    ) -> Result<ModerationApplicationRecoveryRecord, PortError>;
}

#[async_trait]
pub trait ModerationReadPort: Send + Sync {
    async fn read_report(
        &self,
        context: PortContext,
        report_id: Uuid,
    ) -> Result<Option<ModerationReportRecord>, PortError>;

    async fn read_case(
        &self,
        context: PortContext,
        case_id: Uuid,
    ) -> Result<Option<ModerationCaseRecord>, PortError>;

    async fn read_decision(
        &self,
        context: PortContext,
        decision_id: Uuid,
    ) -> Result<Option<ModerationDecisionRecord>, PortError>;

    async fn list_queue(
        &self,
        context: PortContext,
        filter: ModerationQueueFilter,
    ) -> Result<Vec<ModerationCaseRecord>, PortError>;
}
