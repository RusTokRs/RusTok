use super::*;

impl PostgresCommentsTcpDelegationScheduleAuditSourceRetryPolicy {
    /// Records a failed publication only while the exact claim is still active.
    ///
    /// This is the runner composition entry point. The expiry fence prevents a
    /// worker that resumed after its lease expired from scheduling a retry or
    /// terminalizing a row before a newer claimant takes ownership.
    pub async fn record_active_failure(
        &self,
        claim: CommentsTcpDelegationScheduleAuditHandoffClaim,
        failure: CommentsTcpDelegationScheduleAuditHandoffError,
    ) -> std::result::Result<
        CommentsTcpDelegationScheduleAuditSourceFailureTransition,
        CommentsTcpDelegationScheduleAuditSourceRetryPolicyError,
    > {
        // Both public entrypoints have identical authority requirements.
        // Keep a single lock-and-settle implementation to prevent drift.
        self.record_failure(claim, failure).await
    }
}

#[cfg(test)]
mod active_failure_tests {
    use super::*;

    #[test]
    fn runner_failure_recording_repeats_the_active_claim_fence() {
        let claim = CommentsTcpDelegationScheduleAuditHandoffClaim::from_parts_for_test(
            Uuid::new_v4(),
            Uuid::new_v4(),
            3,
        );
        let statement = record_failure_statement(
            claim,
            CommentsTcpDelegationScheduleAuditSourceFailureCode::Unavailable,
            8,
            30,
        );
        let sql = statement.sql.as_str();
        assert!(sql.contains("handoff_claim_token = $2"));
        assert!(sql.contains("handoff_attempt_count = $3"));
        assert!(sql.contains("handoff_claim_expires_at > observed.checked_at"));
        assert!(sql.contains("handoff_next_attempt_at"));
        assert!(sql.contains("attempt_budget_exhausted"));
    }
}
