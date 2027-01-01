use std::{
    collections::BTreeMap,
    error::Error,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use rustok_artifact_node_agent::{
    NativeReadinessObserver, NativeRolePreparer, NativeServingHandoff, NativeServingObservation,
    NativeServingStatus,
};
use rustok_artifact_node_transport::{
    ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE, ModuleArtifactNodeAgentIdentity,
    NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION, NativeDistributionAgentGrpcService,
    StaticModuleArtifactNodeAgentAuthenticator,
    proto::{
        ClaimAssignmentRequest, claim_assignment_response,
        native_distribution_agent_service_client::NativeDistributionAgentServiceClient,
    },
};
use rustok_modules::{
    ModuleReconciliationPhase, ModuleStaticDistributionAgentPort,
    ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionAssignmentWorkItem,
    ModuleStaticDistributionRole,
};
use rustok_runtime::{
    InstanceLayout, InstancePlacement, RoleMaterializationRequest, materialize_role,
    prepare_instance_layout, snapshot_native_role_for_probe,
};
use rustok_worker_transport::{
    MutualTlsListenerConfig, PeerCertificateFingerprint, WorkerAdmission,
};
use sha2::{Digest, Sha256};
use tokio::{
    net::TcpListener,
    process::Command,
    time::{Instant, sleep, timeout},
};
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity, server::TcpIncoming};
use uuid::Uuid;

/// Hash the actual fixture executable without loading the complete image into memory.
pub(super) fn executable_digest(executable: &Path) -> io::Result<String> {
    let mut digest = Sha256::new();
    let mut binary = File::open(executable)?;
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = binary.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("sha256:{}", hex::encode(digest.finalize())))
}

pub(super) struct Fixture {
    tls_dir: PathBuf,
    executable: PathBuf,
    pub(super) digest: String,
}

impl Fixture {
    pub(super) fn from_env() -> Result<Self, Box<dyn Error + Send + Sync>> {
        Self::from_executable(std::env::current_exe()?)
    }

    pub(super) fn from_executable(
        executable: PathBuf,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let dir = std::env::var("RUSTOK_NATIVE_AGENT_TEST_TLS_DIR")?;
        Self::from_executable_with_tls(executable, dir.into())
    }

    pub(super) fn from_executable_with_tls(
        executable: PathBuf,
        tls_dir: PathBuf,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let digest = executable_digest(&executable)?;
        Ok(Self {
            tls_dir,
            executable,
            digest,
        })
    }

    /// Use only the bytes staged by the installer. No fixture-side cache copy,
    /// materialization or owner report may stand in for the native agent.
    pub(super) async fn prepare_cached(
        &self,
        owner: impl ModuleStaticDistributionAgentPort + 'static,
        layout: InstanceLayout,
        request: RoleMaterializationRequest,
    ) -> Result<ModuleStaticDistributionAssignmentReportReceipt, Box<dyn Error + Send + Sync>> {
        self.with_controller(owner, |endpoint, tls, node| async move {
            assert_eq!(request.artifact_digest, self.digest);
            // The installer identity is authenticated by the CA, but only
            // the separately authorized executor may claim the native role.
            let installer_tls = ClientTlsConfig::new()
                .domain_name("localhost")
                .ca_certificate(Certificate::from_pem(fs::read(
                    self.tls_dir.join("ca.crt"),
                )?))
                .identity(Identity::from_pem(
                    fs::read(self.tls_dir.join("allowed.crt"))?,
                    fs::read(self.tls_dir.join("allowed.key"))?,
                ));
            let mut denied =
                NativeRolePreparer::connect(endpoint.clone(), installer_tls, node, layout.clone())
                    .await?;
            assert!(
                denied.prepare_next().await.is_err(),
                "installer certificate must not claim the agent role"
            );
            drop(denied);
            let mut preparer = NativeRolePreparer::connect(endpoint, tls, node, layout.clone())
                .await?
                .with_startup_probe(true);
            let receipt = preparer
                .prepare_next()
                .await?
                .ok_or("native owner has no preparation assignment")?;
            assert_eq!(receipt.rollout_id, request.operation_id);
            assert_eq!(receipt.phase, ModuleReconciliationPhase::Prepared);
            assert_eq!(receipt.role, ModuleStaticDistributionRole::Monolith);
            assert!(receipt.created);
            let materialized = rustok_runtime::verify_materialized_role(&layout, &request)?;
            assert_eq!(materialized.artifact_digest, self.digest);
            assert!(
                preparer.prepare_next().await?.is_none(),
                "Prepared cannot be claimed twice"
            );
            Ok(receipt)
        })
        .await
    }

    pub(super) async fn verify(
        &self,
        owner: impl ModuleStaticDistributionAgentPort + 'static,
        rollout_id: Uuid,
    ) -> Result<(Uuid, ModuleStaticDistributionAssignmentReportReceipt), Box<dyn Error + Send + Sync>>
    {
        self.with_controller(owner, |endpoint, tls, node| async move {
            let mut control = NativeDistributionAgentServiceClient::new(
                endpoint.clone().tls_config(tls.clone())?.connect().await?,
            );
            let claimed = control
                .claim_assignment(ClaimAssignmentRequest {
                    protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
                })
                .await?
                .into_inner();
            let Some(claim_assignment_response::Result::WorkItemJson(bytes)) = claimed.result
            else {
                return Err("no Prepared assignment from PostgreSQL".into());
            };
            let work =
                serde_json::from_slice::<ModuleStaticDistributionAssignmentWorkItem>(&bytes)?;
            assert_eq!(work.rollout.rollout_id, rollout_id);
            assert_eq!(work.assignment.phase, ModuleReconciliationPhase::Prepared);
            let tmp = tempfile::tempdir()?;
            let layout = InstanceLayout::resolve(
                InstancePlacement::new(tmp.path().join("instance").display().to_string()),
                tmp.path(),
            )?;
            prepare_instance_layout(&layout)?;
            let staged = layout.deployment_cache_entry(&self.digest)?;
            fs::create_dir_all(staged.parent().ok_or("missing staged parent")?)?;
            fs::copy(&self.executable, staged)?;
            let request = RoleMaterializationRequest {
                operation_id: rollout_id,
                role: work.assignment.role.as_str().into(),
                bundle_digest: work.rollout.bundle_root_digest.clone(),
                artifact_digest: self.digest.clone(),
            };
            materialize_role(&layout, request.clone())?;
            let snapshot = snapshot_native_role_for_probe(&layout, &request)?;
            let port_file = tmp.path().join("port");
            let status_file = tmp.path().join("status");
            fs::write(&status_file, b"degraded")?;
            let mut child = Command::new(snapshot.executable())
                .args(["--ignored", "--exact", "native_handoff::serve_fixture"])
                .env_clear()
                .env("RUSTOK_TEST_NATIVE_PORT_FILE", &port_file)
                .env("RUSTOK_TEST_NATIVE_STATUS_FILE", &status_file)
                .current_dir(snapshot.working_directory())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .kill_on_drop(true)
                .spawn()?;
            let deadline = Instant::now() + Duration::from_secs(10);
            let port = loop {
                if let Ok(text) = fs::read_to_string(&port_file)
                    && let Ok(port) = text.parse()
                {
                    break port;
                }
                if child.try_wait()?.is_some() || Instant::now() >= deadline {
                    return Err("native readiness fixture did not bind".into());
                }
                sleep(Duration::from_millis(20)).await;
            };
            let mut observer = NativeReadinessObserver::connect(endpoint, tls, node).await?;
            for (status, expected) in [
                ("degraded", NativeServingStatus::Degraded),
                ("unhealthy", NativeServingStatus::Unhealthy),
            ] {
                fs::write(&status_file, status)?;
                let not_ready = observer
                    .observe_and_report_healthy(&work, &snapshot, &mut child, port)
                    .await?;
                assert!(matches!(not_ready, NativeServingHandoff::NotReady(value)
                    if value.status == expected));
            }
            fs::write(&status_file, b"ok")?;
            let NativeServingHandoff::Recorded(receipt) = observer
                .observe_and_report_healthy(&work, &snapshot, &mut child, port)
                .await?
            else {
                return Err("explicit readiness did not produce an owner receipt".into());
            };
            assert!(receipt.created);
            assert_eq!(receipt.phase, ModuleReconciliationPhase::Healthy);
            // A successful owner report consumes the exact claim.
            assert!(
                observer
                    .observe_and_report_healthy(&work, &snapshot, &mut child, port)
                    .await
                    .is_err()
            );
            child.kill().await?;
            Ok((work.claim_id, receipt))
        })
        .await
    }

    pub(super) async fn verify_wrong_database_rejected(
        &self,
        layout: &InstanceLayout,
        environment: &BTreeMap<String, String>,
        wrong_database: &str,
        release_id: Uuid,
        node_id: Uuid,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let reserve = TcpListener::bind("127.0.0.1:0").await?;
        let port = reserve.local_addr()?.port();
        let mut child = Command::new(&self.executable)
            .arg("native-managed")
            .env_clear()
            .envs(environment)
            .env("RUSTOK_INSTANCE_ROOT", layout.root())
            .env("RUSTOK_ARTIFACT_NODE_ID", node_id.to_string())
            .env("RUSTOK_CORE_INSTALL_RELEASE_ID", release_id.to_string())
            .env("DATABASE_URL", wrong_database)
            .env("DATABASE_AUTO_MIGRATE", "false")
            .env("RUSTOK_BINDING", "127.0.0.1")
            .env("RUSTOK_PORT", port.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .stdin(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let control = child
            .stdin
            .take()
            .ok_or("managed Core control pipe missing")?;
        let output = timeout(Duration::from_secs(20), child.wait_with_output()).await??;
        drop(control);
        assert!(!output.status.success());
        let message = String::from_utf8(output.stderr)?;
        if !message
            .contains("connected to a different PostgreSQL database than the signed preparation")
        {
            return Err(
                "negative launch was not rejected by the signed database identity gate".into(),
            );
        }
        Ok(())
    }

    pub(super) async fn verify_worker_start_is_fenced(
        &self,
        layout: &InstanceLayout,
        environment: &BTreeMap<String, String>,
        db: &sea_orm::DatabaseConnection,
        release_id: Uuid,
        node_id: Uuid,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        use sea_orm::{ConnectionTrait, DbBackend, Statement};

        let mut url = url::Url::parse(&environment["DATABASE_URL"])?;
        const APP_NAME: &str = "rustok_managed_no_worker_permit";
        url.query_pairs_mut()
            .append_pair("application_name", APP_NAME);
        let reserve = TcpListener::bind("127.0.0.1:0").await?;
        let port = reserve.local_addr()?.port();
        drop(reserve);
        let mut child = Command::new(&self.executable)
            .arg("native-managed")
            .env_clear()
            .envs(environment)
            .env("RUSTOK_INSTANCE_ROOT", layout.root())
            .env("RUSTOK_ARTIFACT_NODE_ID", node_id.to_string())
            .env("RUSTOK_CORE_INSTALL_RELEASE_ID", release_id.to_string())
            .env("DATABASE_URL", url.as_str())
            .env("DATABASE_AUTO_MIGRATE", "false")
            .env("RUSTOK_BINDING", "127.0.0.1")
            .env("RUSTOK_PORT", port.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .stdin(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(12);
        // Do not confuse an executable that never started with a gated one.
        // Observe its completed target measurement on the actual PostgreSQL
        // session, then confirm the boot process is waiting with no listener.
        loop {
            let measured = db
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT 1 FROM pg_catalog.pg_stat_activity
                 WHERE application_name = $1 AND datname = current_database()
                   AND state = 'idle' AND query LIKE '%pg_control_system%'",
                    [APP_NAME.into()],
                ))
                .await?
                .is_some();
            if measured {
                break;
            }
            if child.try_wait()?.is_some() || Instant::now() >= deadline {
                return Err("signed child did not reach the measured worker-start gate".into());
            }
            sleep(Duration::from_millis(50)).await;
        }
        sleep(Duration::from_millis(300)).await;
        assert!(child.try_wait()?.is_none());
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err()
        );
        drop(
            child
                .stdin
                .take()
                .ok_or("managed Core control pipe missing")?,
        );
        assert!(
            timeout(Duration::from_secs(5), child.wait())
                .await??
                .success()
        );
        Ok(())
    }

    /// Run the actual agent supervisor against the caller's existing layout.
    /// Only the caller may arrange artifact staging; stock apply must supply
    /// the cache itself, while an agent-only test may explicitly seed it.
    pub(super) async fn verify_supervised<F, Fut>(
        &self,
        owner: impl ModuleStaticDistributionAgentPort + 'static,
        layout: InstanceLayout,
        environment: &BTreeMap<String, String>,
        agent: PathBuf,
        verify_active: F,
    ) -> Result<(), Box<dyn Error + Send + Sync>>
    where
        F: FnOnce(u16) -> Fut,
        Fut: std::future::Future<Output = Result<(), Box<dyn Error + Send + Sync>>>,
    {
        self.with_controller(owner, |endpoint, _tls, node| async move {
            let private = TcpListener::bind("127.0.0.1:0").await?;
            let ingress = TcpListener::bind("127.0.0.1:0").await?;
            let child_port = private.local_addr()?.port();
            let ingress_port = ingress.local_addr()?.port();
            drop(private);
            drop(ingress);

            let config = layout.config().join("native-first-install-pilot.json");
            let config_bytes = serde_json::to_vec(&serde_json::json!({
                "child_port": child_port, "ingress_port": ingress_port, "environment": environment
            }))?;
            {
                use std::os::unix::fs::OpenOptionsExt;
                let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&config)?;
                file.write_all(&config_bytes)?;
            }
            let mut process = Command::new(agent)
                .env_clear()
                .env("RUSTOK_ARTIFACT_NODE_AGENT_MODE", "native_first_install")
                .env("RUSTOK_ARTIFACT_NODE_AGENT_FIRST_INSTALL_CONFIG", config)
                .env("RUSTOK_INSTANCE_ROOT", layout.root())
                .env("RUSTOK_ARTIFACT_NODE_AGENT_NODE_ID", node.to_string())
                .env("RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_ENDPOINT", endpoint.uri().to_string().trim_end_matches('/'))
                .env("RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_CLIENT_CERT_PEM", self.tls_dir.join("executor.crt"))
                .env("RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_CLIENT_KEY_PEM", self.tls_dir.join("executor.key"))
                .env("RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_SERVER_CA_PEM", self.tls_dir.join("ca.crt"))
                .env("RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_SERVER_DOMAIN", "localhost")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .spawn()?;
            let pid = process.id().ok_or("local supervisor has no PID")?;
            let verification = tokio::select! {
                observed = timeout(Duration::from_secs(85), verify_active(ingress_port)) => observed,
                status = process.wait() => {
                    let mut diagnostic = String::new();
                    if let Some(stderr) = process.stderr.take() {
                        use tokio::io::AsyncReadExt;
                        stderr.take(4096).read_to_string(&mut diagnostic).await?;
                    }
                    return Err(format!("local supervisor exited before Active: {}; {}", status?, diagnostic.trim()).into());
                }
            };
            let stopped = Command::new("/bin/kill").args(["-TERM", &pid.to_string()]).status().await?;
            assert!(stopped.success());
            let output = timeout(Duration::from_secs(25), process.wait_with_output()).await??;
            if !output.status.success() {
                return Err(format!("local supervisor did not finish the requested drain: {}", String::from_utf8_lossy(&output.stderr)).into());
            }
            verification??;
            assert!(!layout.run().join("native-first-install.lock").exists());
            let _closed_ingress = TcpListener::bind(("127.0.0.1", ingress_port)).await?;
            let _closed_child = TcpListener::bind(("127.0.0.1", child_port)).await?;
            Ok(())
        }).await
    }

    pub(super) async fn verify_local_http(port: u16) -> Result<(), Box<dyn Error + Send + Sync>> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for route in ["/health", "/health/ready"] {
            let mut conn = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
            let request =
                format!("GET {route} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
            conn.write_all(request.as_bytes()).await?;
            let mut response = String::new();
            timeout(
                Duration::from_secs(4),
                conn.take(4096).read_to_string(&mut response),
            )
            .await??;
            assert!(
                response.starts_with("HTTP/1.1 200 "),
                "{route} did not return HTTP 200"
            );
        }
        Ok(())
    }

    pub(super) async fn verify_installed_admin(
        port: u16,
        password: &str,
        profile: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let token = Self::verify_installed_login(port, password).await?;
        let catalog = Self::install_fixture_json(
            port,
            "/api/graphql",
            Some(&token),
            serde_json::json!({"query": "{ moduleRegistry(limit: 100) { totalCount rows { moduleSlug } } }"}),
        )
        .await?;
        let page = &catalog["data"]["moduleRegistry"];
        let rows = page["rows"].as_array().ok_or_else(|| {
            let message = catalog["errors"][0]["message"]
                .as_str()
                .unwrap_or("missing moduleRegistry result");
            format!("installer administrator could not read the live module catalog: {message}")
        })?;
        if page["totalCount"].as_u64() != Some(rows.len() as u64) {
            return Err("installer module catalog exceeds the fixture page".into());
        }
        let mut expected = std::collections::BTreeSet::from([
            "auth",
            "cache",
            "channel",
            "email",
            "index",
            "search",
            "outbox",
            "tenant",
            "rbac",
            "translation",
            "backup",
            "modules",
            "events",
            "iggy_connector",
        ]);
        match profile {
            "core" => {}
            "digital_case" => expected.extend([
                "accounting",
                "flex",
                "digital_key",
                "media",
                "digiseller_connector",
            ]),
            "content" => expected.extend([
                "blog",
                "comments",
                "content",
                "flex",
                "forms",
                "forum",
                "media",
                "moderation",
                "navigation",
                "notifications",
                "page_builder",
                "pages",
                "profiles",
                "reactions",
                "seo",
                "social_graph",
                "taxonomy",
            ]),
            _ => return Err("unsupported stock install fixture profile".into()),
        }
        let actual: std::collections::BTreeSet<_> = rows
            .iter()
            .filter_map(|row| row["moduleSlug"].as_str())
            .collect();
        // Membership is build identity, not an assertion about per-tenant
        // activation; enabling a module is a separate owner operation.
        assert_eq!(rows.len(), expected.len());
        assert_eq!(actual, expected);
        Ok(())
    }

    /// Inspect actual public owner projections through the active fixture ingress,
    /// without the administrator token. Both modes must admit the same owners.
    pub(super) async fn verify_installed_content_demo(
        port: u16,
        import_demo: bool,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let data = Self::install_fixture_json(
            port,
            "/api/graphql",
            None,
            serde_json::json!({
                "query": "{ storefrontEnabledModules(limit: 100) }"
            }),
        )
        .await?;
        assert!(data["errors"].is_null(), "public module admission failed");
        let modules = data["data"]["storefrontEnabledModules"]
            .as_array()
            .ok_or("missing effective modules")?;
        for module in [
            "pages",
            "page_builder",
            "blog",
            "forum",
            "taxonomy",
            "navigation",
        ] {
            assert!(
                modules.iter().any(|item| item.as_str() == Some(module)),
                "{module} not enabled"
            );
        }

        for (locale, headline, article_text) in [
            (
                "en",
                "One platform. Many solutions.",
                "RusToK is a universal modular platform built on Rust and Tokio.",
            ),
            (
                "ru",
                "Одна платформа. Множество решений.",
                "RusToK — универсальная модульная платформа на Rust и Tokio.",
            ),
        ] {
            let response = Self::install_fixture_json(
                port,
                "/api/graphql",
                None,
                serde_json::json!({
                    "query": "query DemoPublic($locale: String!) { storefrontHomePage(locale: $locale) { title landing { locale html css artifactHash } } publicBlogPosts(filter: {locale: $locale, perPage: 20}) { items { slug effectiveLocale } nextCursor } article: postBySlug(slug: \"welcome-to-rustok\", locale: $locale) { slug effectiveLocale contentPlainText } forumStorefrontAudienceTopics(locale: $locale, perPage: 20) { items { id slug effectiveLocale solutionReplyId } nextCursor } }",
                    "variables": {"locale": locale}
                }),
            )
            .await?;
            assert!(
                response["errors"].is_null(),
                "public demo projection failed for {locale}"
            );
            let data = &response["data"];
            let home = data
                .get("storefrontHomePage")
                .ok_or("missing homepage projection")?;
            let blog = &data["publicBlogPosts"];
            let article = data
                .get("article")
                .ok_or("missing Blog article projection")?;
            let forum = &data["forumStorefrontAudienceTopics"];
            let posts = blog["items"]
                .as_array()
                .ok_or("missing public Blog items")?;
            let topics = forum["items"]
                .as_array()
                .ok_or("missing public Forum items")?;
            assert!(blog["nextCursor"].is_null());
            assert!(forum["nextCursor"].is_null());
            if import_demo {
                let landing = &home["landing"];
                assert_eq!(landing["locale"], locale);
                let html = landing["html"]
                    .as_str()
                    .ok_or("missing published homepage markup")?;
                assert!(html.contains(headline));
                assert!(html.contains("/modules/blog") && html.contains("/modules/forum"));
                assert!(html.contains("data-fly-style-id=\"hero-section\""));
                let hero_css = landing["css"]
                    .as_str()
                    .and_then(|css| css.split_once("[data-fly-style-id=\"hero-section\"]{"))
                    .and_then(|(_, suffix)| suffix.split_once('}'))
                    .map(|(declarations, _)| declarations)
                    .ok_or("missing published hero style rule")?;
                assert!(
                    hero_css
                        .split(';')
                        .any(|declaration| declaration == "background-color:#102434")
                );
                assert!(
                    landing["artifactHash"]
                        .as_str()
                        .is_some_and(|hash| !hash.is_empty())
                );
                assert_eq!(posts.len(), 5);
                assert!(
                    posts.iter().any(|post| post["slug"] == "welcome-to-rustok"
                        && post["effectiveLocale"] == locale)
                );
                assert_eq!(article["slug"], "welcome-to-rustok");
                assert_eq!(article["effectiveLocale"], locale);
                assert!(
                    article["contentPlainText"]
                        .as_str()
                        .is_some_and(|text| text.contains(article_text)),
                    "public Blog article body missing for {locale}"
                );
                assert_eq!(topics.len(), 4);
                assert!(
                    topics
                        .iter()
                        .any(|topic| topic["slug"] == "welcome-to-forum")
                );
                if locale == "ru" {
                    let faq = topics
                        .iter()
                        .find(|topic| topic["slug"] == "first-run-faq")
                        .ok_or("missing public Forum FAQ")?;
                    Self::verify_installed_forum_faq(port, faq).await?;
                }
            } else {
                assert!(home.is_null(), "demo-off installation assigned a homepage");
                assert!(
                    article.is_null(),
                    "demo-off installation exposed a Blog article"
                );
                assert!(
                    posts.is_empty(),
                    "demo-off installation published Blog posts"
                );
                assert!(
                    topics.is_empty(),
                    "demo-off installation published Forum topics"
                );
            }
        }
        Ok(())
    }

    async fn verify_installed_forum_faq(
        port: u16,
        faq: &serde_json::Value,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        assert_eq!(faq["effectiveLocale"], "ru");
        let topic_id = Uuid::parse_str(faq["id"].as_str().ok_or("missing Forum FAQ identifier")?)?;
        let reply_id = Uuid::parse_str(
            faq["solutionReplyId"]
                .as_str()
                .ok_or("missing Forum accepted reply identifier")?,
        )?;
        let discussion = Self::install_fixture_json(
            port,
            "/api/graphql",
            None,
            serde_json::json!({
                "query": "query DemoDiscussion($topicId: UUID!) { topic: forumStorefrontAudienceTopic(id: $topicId, locale: \"ru\") { id slug effectiveLocale bodyPlainText solutionReplyId canManageSolution } replies: forumStorefrontAudienceReplies(topicId: $topicId, locale: \"ru\", perPage: 20) { items { id topicId effectiveLocale isSolution contentPlainText } nextCursor } }",
                "variables": {"topicId": topic_id.to_string()}
            }),
        )
        .await?;
        assert!(discussion["errors"].is_null(), "public Forum detail failed");
        let thread = &discussion["data"]["topic"];
        assert_eq!(thread["id"], topic_id.to_string());
        assert_eq!(thread["slug"], "first-run-faq");
        assert_eq!(thread["effectiveLocale"], "ru");
        assert_eq!(thread["solutionReplyId"], reply_id.to_string());
        assert_eq!(thread["canManageSolution"], false);
        assert!(
            thread["bodyPlainText"]
                .as_str()
                .is_some_and(|text| text.contains("Вопрос: На каких портах"))
        );
        let replies = &discussion["data"]["replies"];
        assert!(replies["nextCursor"].is_null());
        let items = replies["items"]
            .as_array()
            .ok_or("missing public replies")?;
        assert_eq!(items.len(), 1);
        let accepted = &items[0];
        assert_eq!(accepted["id"], reply_id.to_string());
        assert_eq!(accepted["topicId"], topic_id.to_string());
        assert_eq!(accepted["effectiveLocale"], "ru");
        assert_eq!(accepted["isSolution"], true);
        assert!(
            accepted["contentPlainText"]
                .as_str()
                .is_some_and(|text| text.contains("http://localhost:5150/admin"))
        );
        Ok(())
    }

    pub(super) async fn verify_installed_login(
        port: u16,
        password: &str,
    ) -> Result<String, Box<dyn Error + Send + Sync>> {
        let login = Self::install_fixture_json(
            port,
            "/api/auth/login",
            None,
            serde_json::json!({"email": "installer@example.invalid", "password": password}),
        )
        .await?;
        login["access_token"]
            .as_str()
            .filter(|token| {
                !token.is_empty()
                    && token.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
                    })
            })
            .map(str::to_owned)
            .ok_or_else(|| "installer admin did not receive a token".into())
    }

    async fn install_fixture_json(
        port: u16,
        path: &str,
        token: Option<&str>,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, Box<dyn Error + Send + Sync>> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let body = serde_json::to_vec(&body)?;
        let auth = token
            .map(|token| format!("Authorization: Bearer {token}\r\n"))
            .unwrap_or_default();
        let headers = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nx-tenant-slug: installer\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len(),
        );
        let mut conn = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        conn.write_all(headers.as_bytes()).await?;
        conn.write_all(&body).await?;
        let mut response = String::new();
        timeout(
            Duration::from_secs(8),
            conn.take(262144).read_to_string(&mut response),
        )
        .await??;
        if !response.starts_with("HTTP/1.1 200 ") {
            return Err("installed HTTP verification failed".into());
        }
        let (_, body) = response
            .split_once("\r\n\r\n")
            .ok_or("invalid installer HTTP response")?;
        serde_json::from_str(body).map_err(|_| "invalid installer JSON response".into())
    }

    pub(super) async fn verify_managed(
        &self,
        owner: impl ModuleStaticDistributionAgentPort + 'static,
        rollout_id: Uuid,
        layout: InstanceLayout,
        environment: &BTreeMap<String, String>,
        while_owned: impl std::future::Future<Output = Result<(), Box<dyn Error + Send + Sync>>>,
    ) -> Result<NativeServingObservation, Box<dyn Error + Send + Sync>> {
        self.with_controller(owner, |endpoint, tls, node| async move {
            prepare_instance_layout(&layout)?;
            let staged = layout.deployment_cache_entry(&self.digest)?;
            fs::create_dir_all(staged.parent().ok_or("missing staged parent")?)?;
            fs::copy(&self.executable, staged)?;
            let mut preparer =
                NativeRolePreparer::connect(endpoint.clone(), tls.clone(), node, layout.clone())
                    .await?;
            let receipt = preparer
                .prepare_next()
                .await?
                .ok_or("owner has no first-install preparation")?;
            assert_eq!(receipt.rollout_id, rollout_id);
            assert_eq!(receipt.phase, ModuleReconciliationPhase::Prepared);

            let reserve = TcpListener::bind("127.0.0.1:0").await?;
            let port = reserve.local_addr()?.port();
            drop(reserve);
            let mut observer = NativeReadinessObserver::connect(endpoint, tls, node).await?;
            let mut serving = observer
                .start_managed_first_install(rollout_id, &layout, port, environment)
                .await?;
            let observed = serving.observation().clone();
            assert_eq!(observed.status, NativeServingStatus::Ok);
            let competing = observer
                .start_managed_first_install(rollout_id, &layout, port, environment)
                .await;
            assert!(matches!(competing, Err(message) if message.contains("launch already held")));
            let NativeServingHandoff::Recorded(healthy) =
                serving.report_healthy(&mut observer).await?
            else {
                return Err("live Core did not durably acknowledge Healthy".into());
            };
            assert!(healthy.created);
            assert_eq!(healthy.phase, ModuleReconciliationPhase::Healthy);
            assert_eq!(healthy.rollout_id, rollout_id);

            let result = while_owned.await;
            let socket = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
            drop(socket);
            let exit = serving
                .verify_loopback_traffic_and_drain(&mut observer)
                .await?;
            assert_ne!(exit.pid(), 0);
            assert_eq!(exit.artifact_digest(), observed.artifact_digest);
            assert!(!layout.run().join("native-first-install.lock").exists());
            let _reaped = TcpListener::bind(("127.0.0.1", port)).await?;
            result?;
            Ok(observed)
        })
        .await
    }

    async fn with_controller<T, F, Fut>(
        &self,
        owner: impl ModuleStaticDistributionAgentPort + 'static,
        run: F,
    ) -> Result<T, Box<dyn Error + Send + Sync>>
    where
        F: FnOnce(Endpoint, ClientTlsConfig, Uuid) -> Fut,
        Fut: std::future::Future<Output = Result<T, Box<dyn Error + Send + Sync>>>,
    {
        let node = Uuid::parse_str(super::FIXTURE_NODE)?;
        let read = |name: &str| fs::read(self.tls_dir.join(name));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let config = MutualTlsListenerConfig::new(
            address,
            read("server.crt")?,
            read("server.key")?,
            read("ca.crt")?,
            Duration::from_secs(10),
            Duration::from_secs(1),
            4,
            ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
            ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
        )?;
        let tls = ClientTlsConfig::new()
            .domain_name("localhost")
            .ca_certificate(Certificate::from_pem(read("ca.crt")?))
            .identity(Identity::from_pem(
                read("executor.crt")?,
                read("executor.key")?,
            ));
        let endpoint = Endpoint::from_shared(format!("https://{address}"))?
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(5));
        let fingerprint = String::from_utf8(read("executor.sha256")?)?;
        let auth = StaticModuleArtifactNodeAgentAuthenticator::new([(
            PeerCertificateFingerprint::parse(fingerprint.trim())?,
            ModuleArtifactNodeAgentIdentity::new(node, "installer-fixture")?
                .with_native_execution(),
        )])?;
        let service = NativeDistributionAgentGrpcService::new(
            Arc::new(owner),
            auth,
            WorkerAdmission::from_listener(&config)?,
        )
        .into_tonic_service(config.max_message_size);
        let server = config.server()?.add_service(service);
        let (shutdown, stopping) = tokio::sync::oneshot::channel::<()>();
        let mut task = tokio::task::JoinSet::new();
        task.spawn(
            server.serve_with_incoming_shutdown(TcpIncoming::from(listener), async {
                // Closing the sender is the fixture's graceful shutdown signal.
                assert!(
                    stopping.await.is_err(),
                    "fixture shutdown must close the sender"
                );
            }),
        );

        let result = run(endpoint, tls, node).await;
        drop(shutdown);
        match timeout(Duration::from_secs(5), task.join_next()).await {
            Ok(done) => done.ok_or("missing registered native controller task")???,
            Err(error) => {
                task.abort_all();
                return Err(error.into());
            }
        }
        result
    }
}

// Executed as a child of the integration test from the private verified copy.
// This only models aggregate HTTP readiness; it is not a Core process.
#[test]
#[ignore = "child process of the disposable native handoff fixture"]
fn serve_fixture() -> io::Result<()> {
    let Some(port_file) = std::env::var_os("RUSTOK_TEST_NATIVE_PORT_FILE") else {
        return Ok(());
    };
    let status_file = std::env::var_os("RUSTOK_TEST_NATIVE_STATUS_FILE")
        .ok_or_else(|| io::Error::other("missing readiness status file"))?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    fs::write(port_file, listener.local_addr()?.port().to_string())?;
    for stream in listener.incoming() {
        let mut stream = stream?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        // Consume headers, bounded, before closing the connection.
        let mut request = Vec::new();
        let mut byte = [0_u8; 1];
        while request.len() < 4096 && !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            request.push(byte[0]);
        }
        if !request.starts_with(b"GET /health/ready HTTP/1.1\r\n") {
            return Err(io::Error::other("unexpected readiness request"));
        }
        let status = fs::read_to_string(&status_file)?;
        let code = if status == "unhealthy" {
            "503 Service Unavailable"
        } else {
            "200 OK"
        };
        let body = format!(r#"{{"status":"{status}"}}"#);
        write!(
            stream,
            "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
    }
    Ok(())
}
