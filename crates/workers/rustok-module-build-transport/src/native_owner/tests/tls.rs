use super::*;
use rustok_worker_transport::{MutualTlsClientConfig, MutualTlsListenerConfig, WorkerAdmission};
use std::{path::Path, process::Command, time::Duration};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Endpoint;

pub(super) struct TlsFixture {
    dir: tempfile::TempDir,
}

fn openssl(dir: &Path, args: &[&str]) -> Vec<u8> {
    let out = Command::new("openssl")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "openssl fixture failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

impl TlsFixture {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        assert!(dir.path().is_dir());
        openssl(
            dir.path(),
            &[
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-sha256",
                "-days",
                "2",
                "-subj",
                "/CN=native-fixture-ca",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-addext",
                "keyUsage=critical,keyCertSign,cRLSign",
                "-keyout",
                "ca.key",
                "-out",
                "ca.pem",
            ],
        );
        for name in ["server", "worker", "other"] {
            let key = format!("{name}.key");
            let csr = format!("{name}.csr");
            let pem = format!("{name}.pem");
            let ext = format!("{name}.ext");
            let cn = format!("/CN={name}");
            openssl(
                dir.path(),
                &[
                    "req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", &cn, "-keyout", &key,
                    "-out", &csr,
                ],
            );
            std::fs::write(dir.path().join(&ext),if name=="server" {
                "basicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n"
            }else{"basicConstraints=CA:FALSE\nextendedKeyUsage=clientAuth\n"}).unwrap();
            openssl(
                dir.path(),
                &[
                    "x509",
                    "-req",
                    "-in",
                    &csr,
                    "-CA",
                    "ca.pem",
                    "-CAkey",
                    "ca.key",
                    "-CAcreateserial",
                    "-days",
                    "2",
                    "-sha256",
                    "-extfile",
                    &ext,
                    "-out",
                    &pem,
                ],
            );
        }
        Self { dir }
    }
    pub(super) fn file_path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }
    fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.dir.path().join(name)).unwrap()
    }
    pub(super) fn peer(&self, name: &str) -> PeerCertificateFingerprint {
        let pem = format!("{name}.pem");
        let der = openssl(self.dir.path(), &["x509", "-in", &pem, "-outform", "DER"]);
        PeerCertificateFingerprint::parse(sha2_local::digest(&der)).unwrap()
    }
    pub(super) fn client(&self, name: &str) -> MutualTlsClientConfig {
        MutualTlsClientConfig::new(
            self.read(&format!("{name}.pem")),
            self.read(&format!("{name}.key")),
            self.read("ca.pem"),
            "localhost",
        )
        .unwrap()
    }
    pub(super) async fn serve<P: NativeBuildOwnerPort>(
        &self,
        port: Arc<P>,
    ) -> (Endpoint, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let config = MutualTlsListenerConfig {
            address: addr,
            certificate_pem: self.read("server.pem"),
            private_key_pem: self.read("server.key"),
            client_ca_pem: self.read("ca.pem"),
            request_timeout: Duration::from_secs(30),
            admission_timeout: Duration::from_secs(3),
            concurrency_limit: 2,
            max_message_size: NATIVE_OWNER_MAX_MESSAGE_BYTES,
            message_size_ceiling: NATIVE_OWNER_MAX_MESSAGE_BYTES,
        };
        config.validate().unwrap();
        let service = NativeBuildOwnerGrpcService::new(
            port,
            WorkerAdmission::new(1, Duration::from_secs(3)).unwrap(),
            WorkerAdmission::new(1, Duration::from_secs(3)).unwrap(),
        )
        .into_tonic_service();
        let mut server = config.server().unwrap();
        let task = tokio::spawn(async move {
            server
                .add_service(service)
                .serve_with_incoming(TcpListenerStream::new(listener))
                .await
                .unwrap();
        });
        (
            Endpoint::from_shared(format!("https://{addr}")).unwrap(),
            task,
        )
    }
}
