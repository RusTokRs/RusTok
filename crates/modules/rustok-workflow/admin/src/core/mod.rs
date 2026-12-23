mod error;
mod presentation;
mod transport_context;

pub use error::workflow_error_view_model;
pub use presentation::{
    WorkflowRowViewModel, WorkflowStatusPresentation, filter_workflows, workflow_grid_columns,
    workflow_row_view_model,
};
pub use transport_context::{WorkflowAdminTransportContext, workflow_admin_transport_context};

use crate::model::{JournalRequest, PendingWait};

pub fn can_control(status: &str) -> bool {
    status == "RUNNING"
}
pub fn signal_request(
    id: &str,
    wait: &PendingWait,
    payload: &str,
) -> Result<JournalRequest, String> {
    let signal = wait
        .signal
        .as_ref()
        .filter(|v| !v.trim().is_empty())
        .ok_or("No pending signal")?;
    let payload = serde_json::from_str(payload).map_err(|_| "Invalid JSON")?;
    Ok(JournalRequest::Signal {
        execution_id: id.into(),
        step_id: wait.step_id.clone(),
        signal: signal.clone(),
        payload,
    })
}
#[cfg(test)]
mod control_tests {
    use super::*;
    #[test]
    fn controls_pin_the_wait_and_never_signal_timers() {
        let mut wait = PendingWait {
            step_id: "step".into(),
            signal: None,
            wake_at: None,
        };
        assert!(signal_request("run", &wait, "{}").is_err());
        wait.signal = Some("accepted".into());
        assert!(signal_request("run", &wait, "{").is_err());
        assert!(
            matches!(signal_request("run",&wait,"{}"),Ok(JournalRequest::Signal{execution_id,step_id,..}) if execution_id=="run"&&step_id=="step")
        );
        assert!(!can_control("RECONCILIATION_REQUIRED"));
    }
}

pub fn parse_wait(data: serde_json::Value) -> Result<(Option<PendingWait>, bool), String> {
    let manage = data["me"]["permissions"]
        .as_array()
        .is_some_and(|permissions| {
            permissions
                .iter()
                .filter_map(|v| v.as_str())
                .any(|p| matches!(p, "*" | "*:*" | "workflows:*" | "workflows:manage"))
        });
    let wait = serde_json::from_value(data["workflowPendingWait"].clone())
        .map_err(|_| "Invalid wait response".to_string())?;
    Ok((wait, manage))
}
