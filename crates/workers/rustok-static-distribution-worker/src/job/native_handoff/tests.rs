use super::*;
use rustok_modules::OciArtifactReference;
use std::{cell::Cell, fs};

fn lease() -> NativeCandidateLease {
    NativeCandidateLease {
        build_id: Uuid::new_v4(),
        request_id: Uuid::new_v4(),
        worker_id: Uuid::new_v4(),
        lease_id: Uuid::new_v4(),
        issued_at_ms: 100,
        expires_at_ms: 900_100,
    }
}

fn fixture() -> (tempfile::TempDir, Journal, SignedCommand) {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let lease = lease();
    let request = NativeServerHandoffRequest {
        lease_request: NativeCandidateLeaseRequest {
            build_id: lease.build_id,
            request_id: lease.request_id,
        },
        publication_id: Uuid::new_v4(),
        policy_revision: "fixture-policy".into(),
    };
    let reference = |byte: char| OciArtifactReference {
        registry: "registry.example.org".into(),
        repository: "rustok/native".into(),
        digest: format!("sha256:{}", byte.to_string().repeat(64)),
    };
    let command = NativeServerPublicationCommand {
        attempt_id: uuid::Uuid::new_v4(),
        publication_id: request.publication_id,
        lease_request: request.lease_request.clone(),
        lease_id: lease.lease_id,
        artifact: reference('a'),
        signature: reference('b'),
        policy_revision: request.policy_revision.clone(),
    };
    let journal = Journal {
        dir: dir.path().to_owned(),
        request,
        lease,
    };
    let signed = SignedCommand {
        command,
        build_evidence: rustok_modules::NativeServerBuildEvidenceReference {
            artifact: reference('c'),
            signature: reference('d'),
        },
        release_tests: rustok_modules::NativeReleaseTestEvidenceReference {
            artifact: reference('e'),
            signature: reference('f'),
        },
    };
    (dir, journal, signed)
}

#[test]
fn native_release_test_handoff_journal_preserves_exact_signed_command() {
    let (_dir, mut journal, command) = fixture();
    assert!(matches!(
        journal.open_or_reserve(command.command.attempt_id).unwrap(),
        JournalState::Reserved(_)
    ));
    assert!(matches!(
        journal.open_or_reserve(Uuid::new_v4()),
        Err(NativeServerHandoffError::UnsettledAttempt)
    ));

    let mut wrong_attempt = command.clone();
    wrong_attempt.command.attempt_id = Uuid::new_v4();
    assert!(journal.store_signed(&wrong_attempt).is_err());
    let mut foreign = command.clone();
    foreign.command.lease_id = Uuid::new_v4();
    assert!(journal.store_signed(&foreign).is_err());
    let mut alias = command.clone();
    alias.build_evidence.artifact = command.command.artifact.clone();
    assert!(journal.store_signed(&alias).is_err());
    let mut alias_test = command.clone();
    alias_test.release_tests.artifact = command.build_evidence.artifact.clone();
    assert!(journal.store_signed(&alias_test).is_err());
    journal.store_signed(&command).unwrap();
    // A renewed lease changes its deadline only, not journal identity.
    journal.lease.expires_at_ms += 30_000;
    let JournalState::Signed(recovered) = journal.open_or_reserve(Uuid::new_v4()).unwrap() else {
        panic!("lost-response retry must recover the exact signed command");
    };
    assert_eq!(recovered, command);
    foreign = command.clone();
    foreign.build_evidence.signature.digest = format!("sha256:{}", "e".repeat(64));
    assert!(journal.store_signed(&foreign).is_err());
    let JournalState::Signed(recovered) = journal.open_or_reserve(Uuid::new_v4()).unwrap() else {
        panic!("signed command missing")
    };
    assert_eq!(recovered, command);
    journal.lease.worker_id = Uuid::new_v4();
    assert!(journal.open_or_reserve(Uuid::new_v4()).is_err());
}

#[test]
fn native_release_test_handoff_journal_refuses_torn_or_foreign_attempt() {
    let (dir, journal, _) = fixture();
    fs::write(dir.path().join("foreign-workspace"), b"foreign").unwrap();
    assert!(journal.open_or_reserve(Uuid::new_v4()).is_err());
    fs::remove_file(dir.path().join("foreign-workspace")).unwrap();
    assert!(matches!(
        journal.open_or_reserve(Uuid::new_v4()).unwrap(),
        JournalState::Reserved(_)
    ));
    fs::write(
        dir.path().join("native-signed-publication.json"),
        b"{\"publication_id\":",
    )
    .unwrap();
    assert!(journal.open_or_reserve(Uuid::new_v4()).is_err());
}

#[tokio::test]
async fn native_server_handoff_heartbeat_preserves_identity_and_stops_on_refusal() {
    let mut lease = lease();
    let initial = lease.clone();
    let calls = Cell::new(0);
    let renew = |mut observed: NativeCandidateLease| {
        calls.set(calls.get() + 1);
        observed.expires_at_ms += 20;
        std::future::ready(Ok(observed))
    };
    let period = Duration::from_millis(10);
    with_heartbeat(&mut lease, &renew, period, async {
        tokio::time::sleep(Duration::from_millis(55)).await;
        Ok(())
    })
    .await
    .unwrap();
    assert!(calls.get() >= 1);
    assert_eq!(lease.lease_id, initial.lease_id);
    assert_eq!(
        lease.expires_at_ms,
        initial.expires_at_ms + 20 * calls.get()
    );

    let completed = Cell::new(false);
    let rejected = with_heartbeat(
        &mut lease,
        &|_| std::future::ready(Err(NativeCandidateLeaseError::Unauthorized.into())),
        period,
        async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            completed.set(true);
            Ok(())
        },
    )
    .await;
    assert!(matches!(
        rejected,
        Err(NativeServerHandoffError::Lease(
            NativeCandidateLeaseError::Unauthorized
        ))
    ));
    assert!(!completed.get());

    assert!(matches!(
        renew_once(&mut lease, &|mut observed: NativeCandidateLease| {
            observed.worker_id = Uuid::new_v4();
            std::future::ready(Ok(observed))
        })
        .await,
        Err(NativeServerHandoffError::InvalidAttempt)
    ));
}

#[tokio::test]
async fn native_server_handoff_heartbeat_allows_owner_fence_to_settle() {
    // A renewal begins while the operation owns a fence. If the operation
    // is no longer polled during renewal, both futures wait forever.
    let mut lease = lease();
    let fence = tokio::sync::Mutex::new(());
    let guard = fence.lock().await;
    let entered = tokio::sync::Notify::new();
    let renew = |mut observed: NativeCandidateLease| {
        let fence = &fence;
        let entered = &entered;
        async move {
            entered.notify_one();
            let _guard = fence.lock().await;
            observed.expires_at_ms += 20;
            Ok(observed)
        }
    };
    tokio::time::timeout(
        Duration::from_secs(2),
        with_heartbeat(&mut lease, &renew, Duration::from_millis(5), async {
            entered.notified().await;
            drop(guard);
            Ok(())
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(lease.expires_at_ms, 900_120);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn native_server_handoff_revoked_lease_cancels_real_fixed_child() {
    use crate::fixed_process::run_fixed_command;
    use std::process::{Command, Stdio};

    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new("/bin/sh");
    child
        .args([
            "-c",
            "/usr/bin/touch started; /usr/bin/sleep 1; /usr/bin/touch late",
        ])
        .env_clear()
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut lease = lease();
    let renew = |mut observed: NativeCandidateLease| {
        if dir.path().join("started").exists() {
            std::future::ready(Err(NativeCandidateLeaseError::Unauthorized.into()))
        } else {
            observed.expires_at_ms += 20;
            std::future::ready(Ok(observed))
        }
    };
    let result = with_heartbeat(&mut lease, &renew, Duration::from_millis(25), async {
        run_fixed_command(&mut child, Duration::from_secs(3))
            .await
            .unwrap();
        Ok(())
    })
    .await;
    assert!(dir.path().join("started").exists());
    assert!(matches!(
        result,
        Err(NativeServerHandoffError::Lease(
            NativeCandidateLeaseError::Unauthorized
        ))
    ));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(
        !dir.path().join("late").exists(),
        "cancelled child's work must not continue"
    );
}
