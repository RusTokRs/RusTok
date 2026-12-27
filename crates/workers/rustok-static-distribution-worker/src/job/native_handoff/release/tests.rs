use super::*;
use crate::native_release_fixture::{Fixture, digest};
use std::cell::Cell;

fn private_attempt() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

#[tokio::test]
async fn native_release_handoff_replays_exact_bundle_without_preparing_or_signing() {
    let dir = private_attempt();
    let fixture = Fixture::new();
    let journal = ReleaseJournal::new_local(
        dir.path().to_owned(),
        fixture.receipt.clone(),
        fixture.qualification.clone(),
        &fixture.lease,
    )
    .unwrap();
    let mut lease = fixture.lease.clone();
    let prepares = Cell::new(0);
    let publications = Cell::new(0);
    let renew = |mut lease: NativeCandidateLease| {
        lease.expires_at_ms += 100;
        std::future::ready(Ok(lease))
    };
    let prepare = |command: NativeOwnerReleaseRequest| {
        prepares.set(prepares.get() + 1);
        assert_eq!(&command, journal.command());
        std::future::ready(Ok(((), digest('9'))))
    };
    let publish = |()| {
        publications.set(publications.get() + 1);
        std::future::ready(Ok(fixture.bundle.clone()))
    };
    let first = drive_bundle_publication(&journal, &mut lease, &renew, prepare, publish)
        .await
        .unwrap();
    // Owner admission response could be lost after this durable signed
    // intent. Reopen with the same original request and renewed lease.
    let mut retry = fixture.qualification.clone();
    retry.attempt_id = Uuid::new_v4();
    let reopened = ReleaseJournal::new_local(
        dir.path().to_owned(),
        fixture.receipt.clone(),
        retry,
        &lease,
    )
    .unwrap();
    let replay = drive_bundle_publication(&reopened, &mut lease, &renew, prepare, publish)
        .await
        .unwrap();
    assert_eq!(first, replay);
    assert_eq!(prepares.get(), 1);
    assert_eq!(publications.get(), 1);
}

#[tokio::test]
async fn native_release_handoff_unsettled_attempt_never_retries_signing() {
    let dir = private_attempt();
    let fixture = Fixture::new();
    let journal = ReleaseJournal::new_local(
        dir.path().to_owned(),
        fixture.receipt.clone(),
        fixture.qualification.clone(),
        &fixture.lease,
    )
    .unwrap();
    let mut lease = fixture.lease.clone();
    let calls = Cell::new(0);
    let renew = |mut lease: NativeCandidateLease| {
        lease.expires_at_ms += 100;
        std::future::ready(Ok(lease))
    };
    let prepare = |_| std::future::ready(Ok(((), digest('9'))));
    let publish = |()| {
        calls.set(calls.get() + 1);
        std::future::ready(Err(NativeServerHandoffError::Publisher(
            StaticDistributionPublisherError::Publication("fixture lost publisher response".into()),
        )))
    };
    assert!(
        drive_bundle_publication(&journal, &mut lease, &renew, prepare, publish)
            .await
            .is_err()
    );
    assert!(matches!(
        drive_bundle_publication(&journal, &mut lease, &renew, prepare, publish).await,
        Err(NativeServerHandoffError::UnsettledAttempt)
    ));
    assert_eq!(calls.get(), 1);
}

#[tokio::test]
async fn native_release_handoff_refused_qualification_leaves_no_signing_intent() {
    let dir = private_attempt();
    let fixture = Fixture::new();
    let journal = ReleaseJournal::new_local(
        dir.path().to_owned(),
        fixture.receipt.clone(),
        fixture.qualification.clone(),
        &fixture.lease,
    )
    .unwrap();
    let mut lease = fixture.lease.clone();
    let calls = Cell::new(0);
    let renew = |mut lease: NativeCandidateLease| {
        lease.expires_at_ms += 100;
        std::future::ready(Ok(lease))
    };
    let publish = |()| {
        calls.set(calls.get() + 1);
        std::future::ready(Ok(fixture.bundle.clone()))
    };
    let denied = |_| {
        std::future::ready(Err(NativeServerHandoffError::Publication(
            NativeServerPublicationError::Unauthorized,
        )))
    };
    assert!(
        drive_bundle_publication(&journal, &mut lease, &renew, denied, publish)
            .await
            .is_err()
    );
    assert!(matches!(
        journal.inspect().unwrap(),
        ReleaseJournalState::Absent
    ));
    assert_eq!(calls.get(), 0);
    let allowed = |_| std::future::ready(Ok(((), digest('9'))));
    assert!(
        drive_bundle_publication(&journal, &mut lease, &renew, allowed, publish)
            .await
            .is_ok()
    );
    assert_eq!(calls.get(), 1);
}
