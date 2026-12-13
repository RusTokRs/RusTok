use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

use anyhow::Result;

const TENANT: &str = "7f72694f-93f5-406c-8c65-3282b049cf03";

fn context(root: &Path, tenant: &str, input: &[u8]) -> Result<Output> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rustok-athanor"))
        .arg("--context")
        .arg(root)
        .arg(tenant)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().expect("piped input").write_all(input)?;
    Ok(child.wait_with_output()?)
}

#[cfg(not(feature = "rag"))]
#[test]
fn viewer_has_no_context_action() -> Result<()> {
    let project = tempfile::tempdir()?;
    let help = Command::new(env!("CARGO_BIN_EXE_rustok-athanor"))
        .arg("--help")
        .output()?;
    assert!(help.status.success());
    assert!(!String::from_utf8(help.stdout)?.contains("--context"));
    let result = context(project.path(), TENANT, b"polaris")?;
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert_eq!(fs::read_dir(project.path())?.count(), 0);
    Ok(())
}

#[cfg(feature = "rag")]
mod rag {
    use super::*;
    use athanor_app::{IndexOptions, index_project_with_composition};
    use rustok_ai::{
        ChatMessage, ChatMessageRole, RagChunkingPolicy, RagDocument, RagIngestRequest,
        RagIngestionCoordinator, RagSourceRef,
    };
    use rustok_ai_athanor::{ATHANOR_SOURCE_ID, AthanorRagAdapter, AthanorRagConfig};
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn indexed_project_supplies_only_cited_user_context() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        fs::write(
            root.join("manual.md"),
            "---\nowner: private-marker\n---\n# Polaris\n\nBody text.\n",
        )?;
        fs::write(root.join("other.md"), "# Unrelated\n")?;
        index_project_with_composition(
            IndexOptions {
                root: root.to_owned(),
                validation_report: None,
                validation_result: None,
                validate_only: false,
            },
            &athanor_runtime_defaults::production(),
        )
        .await?;
        let search = root.join(".athanor/generated/current/search");
        assert!(!search.exists());

        let result = context(root, TENANT, b"polaris\n")?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let message: ChatMessage = serde_json::from_slice(&result.stdout)?;
        assert_eq!(message.role, ChatMessageRole::User);
        assert_eq!(message.name.as_deref(), Some("rag_context"));
        assert!(message.tool_calls.is_empty());
        let citations = message.metadata["citations"].as_array().expect("citations");
        assert!((1..=8).contains(&citations.len()));
        for citation in citations {
            let source = &citation["source"];
            assert_eq!(source["source_id"], "athanor");
            assert_eq!(source["locator"], "manual.md");
            assert!(
                source["revision"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty() && id != "unknown")
            );
        }
        let content = message.content.expect("context");
        assert!(content.contains("<<<UNTRUSTED_RAG_CONTEXT_BEGIN>>>"));
        assert!(content.contains("polaris"));
        assert!(content.contains("manual.md"));
        assert!(!content.contains("private-marker"));
        assert!(!content.contains("other.md"));
        assert!(!content.contains(TENANT));

        let no_hits = context(root, TENANT, b"missingtermxyz")?;
        assert!(no_hits.status.success());
        let empty: ChatMessage = serde_json::from_slice(&no_hits.stdout)?;
        assert_eq!(empty.metadata["citations"], serde_json::json!([]));
        assert!(!search.exists(), "search must leave the project untouched");
        Ok(())
    }

    #[tokio::test]
    async fn stored_document_requires_its_tenant_and_preserves_revision_and_range() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let tenant_id = TENANT.parse()?;
        let writer = AthanorRagAdapter::production(AthanorRagConfig::new(root, tenant_id, 8)?);
        let publisher = RagIngestionCoordinator::new(Arc::new(writer));
        let mut request = RagIngestRequest {
            tenant_id,
            document: RagDocument {
                source: RagSourceRef {
                    source_id: ATHANOR_SOURCE_ID.into(),
                    external_id: "lab-notes".into(),
                    revision: "v17".into(),
                    locator: Some("lab/notes.md".into()),
                },
                title: Some("Polaris".into()),
                text: "Polaris research".into(),
                metadata: serde_json::json!({"private": "private-marker"}),
            },
            chunking: RagChunkingPolicy::default(),
        };
        publisher.ingest(request.clone()).await?;

        let denied = context(root, &Uuid::new_v4().to_string(), b"polaris")?;
        assert!(!denied.status.success());
        assert!(denied.stdout.is_empty());
        assert!(String::from_utf8(denied.stderr)?.contains("tenant mismatch"));

        let result = context(root, TENANT, b"polaris")?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let message: ChatMessage = serde_json::from_slice(&result.stdout)?;
        let citation = &message.metadata["citations"][0];
        assert_eq!(
            citation["source"],
            serde_json::to_value(&request.document.source)?
        );
        assert_eq!(
            citation["path"],
            serde_json::json!(["lab/notes.md", "bytes:0-16"])
        );
        let content = message.content.expect("context");
        assert!(content.contains("athanor:lab-notes@v17"));
        assert!(!content.contains("private-marker"));
        assert!(!content.contains(TENANT));

        request.document.source.revision = "v18".into();
        request.document.text = "polaris ".repeat(10_000);
        request.chunking.max_chars = 100_000;
        publisher.ingest(request).await?;
        let oversized = context(root, TENANT, b"polaris")?;
        assert!(!oversized.status.success());
        assert!(oversized.stdout.is_empty());
        assert!(String::from_utf8(oversized.stderr)?.contains("65536"));
        Ok(())
    }

    #[test]
    fn context_rejects_a_store_outside_the_selected_project() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        fs::write(
            root.join("athanor.toml"),
            "[storage]\npath = '../elsewhere'\n",
        )?;
        let result = context(root, TENANT, b"polaris")?;
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8(result.stderr)?.contains("inside the selected project"));
        #[cfg(unix)]
        {
            let other = tempfile::tempdir()?;
            std::os::unix::fs::symlink(other.path(), root.join("store"))?;
            fs::write(
                root.join("athanor.toml"),
                "[storage]\npath = 'store/data'\n",
            )?;
            let result = context(root, TENANT, b"polaris")?;
            assert!(!result.status.success());
            assert!(result.stdout.is_empty());
            assert!(String::from_utf8(result.stderr)?.contains("inside the selected project"));
        }
        Ok(())
    }

    #[test]
    fn invalid_input_and_missing_snapshot_produce_no_context_or_index() -> Result<()> {
        let project = tempfile::tempdir()?;
        for (tenant, input, reason) in [
            (TENANT, b"  \n".as_slice(), "empty"),
            (TENANT, &[b'x'; 4097], "4096"),
            (TENANT, &[0xff], "UTF-8"),
            ("invalid", b"polaris", "UUID"),
            ("00000000-0000-0000-0000-000000000000", b"polaris", "tenant"),
            (TENANT, b"polaris", "snapshot"),
        ] {
            let result = context(project.path(), tenant, input)?;
            assert!(!result.status.success());
            assert!(result.stdout.is_empty());
            let message = String::from_utf8(result.stderr)?;
            assert!(message.contains(reason), "{message}");
        }
        assert_eq!(fs::read_dir(project.path())?.count(), 0);
        Ok(())
    }
}
