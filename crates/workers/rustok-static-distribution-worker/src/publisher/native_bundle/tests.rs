use super::*;
use crate::native_release_fixture::{Fixture, reference};
use std::sync::Mutex;

struct FixtureIo {
    fixture: Fixture,
    events: Mutex<Vec<&'static str>>,
    fail_fence: Option<usize>,
    artifact: OciArtifactReference,
    signature: OciArtifactReference,
}

impl FixtureIo {
    fn new() -> Self {
        let fixture = Fixture::new();
        Self {
            artifact: fixture.bundle.artifact.clone(),
            signature: fixture.bundle.signature.clone(),
            fixture,
            events: Mutex::new(Vec::new()),
            fail_fence: None,
        }
    }
    async fn run(&self) -> Result<NativeReleaseBundleReference, StaticDistributionPublisherError> {
        publish_bundle_referrers(
            self,
            &self.fixture.receipt,
            &self.fixture.qualification.build_evidence,
            &self.fixture.qualification.test_evidence,
            b"sealed fixture bytes".to_vec(),
        )
        .await
    }
}

#[async_trait]
impl BundleIo for FixtureIo {
    async fn fence(&self) -> Result<(), StaticDistributionPublisherError> {
        let mut events = self.events.lock().unwrap();
        events.push("fence");
        let count = events.iter().filter(|&&e| e == "fence").count();
        if self.fail_fence == Some(count) {
            return Err(rustok_modules::NativeServerPublicationError::Unauthorized.into());
        }
        Ok(())
    }
    async fn publish(
        &self,
        subject: &OciArtifactReference,
        media_type: &str,
        bytes: Vec<u8>,
    ) -> Result<OciArtifactReference, StaticDistributionPublisherError> {
        let mut events = self.events.lock().unwrap();
        if media_type == NATIVE_RELEASE_BUNDLE_MEDIA_TYPE {
            assert_eq!(subject, &self.fixture.receipt.command.artifact);
            assert_eq!(bytes, b"sealed fixture bytes");
            events.push("bundle");
            Ok(self.artifact.clone())
        } else {
            assert_eq!(media_type, NATIVE_SERVER_SIGNATURE_MEDIA_TYPE);
            assert_eq!(subject, &self.artifact);
            assert_eq!(bytes, b"fixture signature bundle");
            events.push("signature");
            Ok(self.signature.clone())
        }
    }
    async fn sign(
        &self,
        artifact: &OciArtifactReference,
    ) -> Result<Vec<u8>, StaticDistributionPublisherError> {
        assert_eq!(artifact, &self.artifact);
        self.events.lock().unwrap().push("sign");
        Ok(b"fixture signature bundle".to_vec())
    }
}

#[tokio::test]
async fn native_release_handoff_bundle_publisher_fences_every_side_effect() {
    let io = FixtureIo::new();
    assert_eq!(io.run().await.unwrap(), io.fixture.bundle);
    assert_eq!(
        *io.events.lock().unwrap(),
        [
            "fence",
            "bundle",
            "fence",
            "sign",
            "fence",
            "signature",
            "fence"
        ]
    );
    for (fail, prefix) in [
        (1, &["fence"][..]),
        (2, &["fence", "bundle", "fence"][..]),
        (3, &["fence", "bundle", "fence", "sign", "fence"][..]),
        (
            4,
            &[
                "fence",
                "bundle",
                "fence",
                "sign",
                "fence",
                "signature",
                "fence",
            ][..],
        ),
    ] {
        let mut io = FixtureIo::new();
        io.fail_fence = Some(fail);
        assert!(matches!(
            io.run().await,
            Err(StaticDistributionPublisherError::Owner(
                rustok_modules::NativeServerPublicationError::Unauthorized
            ))
        ));
        assert_eq!(io.events.lock().unwrap().as_slice(), prefix);
    }
}

#[tokio::test]
async fn native_release_handoff_bundle_publisher_rejects_alias_before_signing() {
    for old in ['a', 'b', 'c', 'd', 'e', 'f'] {
        let mut io = FixtureIo::new();
        io.artifact = reference(old);
        assert!(io.run().await.is_err());
        assert_eq!(*io.events.lock().unwrap(), ["fence", "bundle"]);
    }
    let mut io = FixtureIo::new();
    io.artifact.repository = "foreign/release".into();
    assert!(io.run().await.is_err());
    assert_eq!(*io.events.lock().unwrap(), ["fence", "bundle"]);
    let mut io = FixtureIo::new();
    io.signature = io.fixture.qualification.test_evidence.signature.clone();
    assert!(io.run().await.is_err());
    assert_eq!(
        *io.events.lock().unwrap(),
        ["fence", "bundle", "fence", "sign", "fence", "signature"]
    );
}

#[test]
fn native_remote_server_subject_refuses_foreign_or_previous_digest_before_signing() {
    let target = OciArtifactPublicationTarget {
        registry: reference('a').registry,
        repository: reference('a').repository,
    };
    let prior = reference('a');
    assert!(super::super::ensure_native_subject(&target, &reference('b'), &[&prior]).is_ok());
    assert!(super::super::ensure_native_subject(&target, &prior, &[&prior]).is_err());
    let mut foreign = reference('b');
    foreign.repository = "different/release".into();
    assert!(super::super::ensure_native_subject(&target, &foreign, &[]).is_err());
}
