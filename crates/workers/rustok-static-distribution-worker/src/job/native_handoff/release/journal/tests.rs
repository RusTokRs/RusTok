use super::*;
use crate::native_release_fixture::{Fixture, digest};

fn fixture() -> (
    tempfile::TempDir,
    Fixture,
    ReleaseJournal,
    NativeOwnerAdmitRequest,
) {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let fixture = Fixture::new();
    let journal = ReleaseJournal::new_local(
        dir.path().to_owned(),
        fixture.receipt.clone(),
        fixture.qualification.clone(),
        &fixture.lease,
    )
    .unwrap();
    let command = NativeOwnerAdmitRequest {
        request: journal.command().clone(),
        bundle: fixture.bundle.clone(),
    };
    (dir, fixture, journal, command)
}

#[test]
fn native_release_handoff_bundle_journal_exact_replay_and_no_resigning() {
    let (dir, mut fixture, journal, command) = fixture();
    let expected = digest('9');
    // The server journal/workspace already exists; only the new release
    // journal pair, not directory emptiness, governs bundle publishing.
    fs::write(
        dir.path().join("native-signed-publication.json"),
        b"existing independently receipted server attempt",
    )
    .unwrap();
    assert!(matches!(
        journal.inspect().unwrap(),
        ReleaseJournalState::Absent
    ));
    journal.reserve(&expected).unwrap();
    assert!(matches!(
        journal.inspect(),
        Err(NativeServerHandoffError::UnsettledAttempt)
    ));
    assert!(journal.reserve(&expected).is_err());

    let mut rival = command.clone();
    rival.request.attempt_id = Uuid::new_v4();
    assert!(journal.store_signed(rival, expected.clone()).is_err());
    let mut wrong = command.clone();
    wrong.request.release_request_id = Uuid::new_v4();
    assert!(journal.store_signed(wrong, expected.clone()).is_err());
    let mut alias = command.clone();
    alias.bundle.artifact = alias.request.test_evidence.artifact.clone();
    assert!(journal.store_signed(alias, expected.clone()).is_err());
    assert!(journal.store_signed(command.clone(), digest('0')).is_err());
    let signed = journal
        .store_signed(command.clone(), expected.clone())
        .unwrap();
    assert!(journal.store_signed(command, expected).is_err());

    fixture.lease.expires_at_ms += 30_000;
    let reopened = ReleaseJournal::new_local(
        dir.path().to_owned(),
        fixture.receipt.clone(),
        fixture.qualification.clone(),
        &fixture.lease,
    )
    .unwrap();
    let ReleaseJournalState::Signed(recovered) = reopened.inspect().unwrap() else {
        panic!("exact signed release missing");
    };
    assert_eq!(recovered, signed);
    let mut changed = fixture.qualification.clone();
    changed.context.trace_id = "foreign".into();
    let different = ReleaseJournal::new_local(
        dir.path().to_owned(),
        fixture.receipt.clone(),
        changed,
        &fixture.lease,
    )
    .unwrap();
    assert!(different.inspect().is_err());
    fixture.lease.worker_id = Uuid::new_v4();
    assert!(
        ReleaseJournal::new_local(
            dir.path().to_owned(),
            fixture.receipt,
            fixture.qualification,
            &fixture.lease
        )
        .is_err()
    );
}

#[test]
fn native_release_handoff_bundle_journal_fails_closed_on_torn_or_orphaned_record() {
    let (dir, _, journal, _) = fixture();
    fs::write(dir.path().join(SIGNED), b"{}").unwrap();
    assert!(journal.inspect().is_err());
    fs::remove_file(dir.path().join(SIGNED)).unwrap();
    journal.reserve(&digest('9')).unwrap();
    fs::write(dir.path().join(SIGNED), b"{\"command\":").unwrap();
    assert!(journal.inspect().is_err());
    assert!(journal.reserve(&digest('9')).is_err());
}
