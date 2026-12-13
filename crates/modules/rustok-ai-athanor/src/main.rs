//! Local, operator-only access to an already indexed Athanor project.
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
};

use anyhow::{Context, Result, bail};
use athanor_app::{HtmlReportOptions, project_html_report_with_composition};

const USAGE: &str = "Usage: rustok-athanor <indexed-project> <new-private-output-directory>";
#[cfg(feature = "rag")]
const CONTEXT_USAGE: &str = "rustok-athanor --context <indexed-project> <tenant-uuid> < query.txt";

#[tokio::main]
async fn main() -> Result<()> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            writeln!(io::stdout(), "{USAGE}")?;
            #[cfg(feature = "rag")]
            writeln!(io::stdout(), "       {CONTEXT_USAGE}")?;
        }
        #[cfg(feature = "rag")]
        [flag, root, tenant] if flag == "--context" => {
            let tenant_id = tenant
                .to_str()
                .and_then(|value| value.parse().ok())
                .context("Expected a tenant UUID")?;
            let message = context(root.into(), tenant_id).await?;
            let mut output = io::stdout().lock();
            output.write_all(&message)?;
            writeln!(output)?;
        }
        #[cfg(feature = "rag")]
        [flag, ..] if flag == "--context" => bail!("Usage: {CONTEXT_USAGE}"),
        [root, output] if root != "--context" => {
            let index = render(root.into(), output.into()).await?;
            writeln!(io::stdout(), "{}", index.display())?;
        }
        _ => bail!("{USAGE}"),
    }
    Ok(())
}

#[cfg(feature = "rag")]
async fn context(root: PathBuf, tenant_id: uuid::Uuid) -> Result<Vec<u8>> {
    use rustok_ai::{RagCoordinator, RagRetrievalPort, RagRetrievalStrategy, RagSearchRequest};
    use rustok_ai_athanor::{ATHANOR_SOURCE_ID, AthanorRagAdapter, AthanorRagConfig};
    use std::{io::Read, sync::Arc};

    const LIMIT: usize = 8;
    const MAX_QUERY_BYTES: u64 = 4096;
    const MAX_MESSAGE_BYTES: usize = 64 * 1024;

    let config = AthanorRagConfig::new(root, tenant_id, LIMIT)?;
    let mut input = Vec::new();
    io::stdin()
        .take(MAX_QUERY_BYTES + 1)
        .read_to_end(&mut input)?;
    if input.len() as u64 > MAX_QUERY_BYTES {
        bail!("Query exceeds {MAX_QUERY_BYTES} bytes");
    }
    let query = std::str::from_utf8(&input)
        .context("Expected a UTF-8 query")?
        .trim();

    // Only this local composition root knows both the provider and the consumer.
    let provider: Arc<dyn RagRetrievalPort> = Arc::new(AthanorRagAdapter::production(config));
    let evidence = RagCoordinator::new(provider, LIMIT)?
        .retrieve(RagSearchRequest {
            tenant_id,
            query: query.to_owned(),
            strategy: RagRetrievalStrategy::Structure,
            limit: LIMIT,
            source_ids: vec![ATHANOR_SOURCE_ID.to_owned()],
        })
        .await?;
    let message = serde_json::to_vec(&evidence.to_untrusted_message()?)?;
    if message.len() > MAX_MESSAGE_BYTES {
        bail!("Context exceeds {MAX_MESSAGE_BYTES} bytes. Use a narrower query");
    }
    Ok(message)
}

async fn render(root: PathBuf, output: PathBuf) -> Result<PathBuf> {
    let root = root.canonicalize().context("Cannot open project")?;
    if !root.is_dir() {
        bail!("The project must be a directory");
    }
    // Athanor replaces its projection directory. Give it a fresh child of
    // a private directory we create exclusively, never a user-owned tree.
    let mut directory = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    directory
        .create(&output)
        .context("Choose a new private output directory")?;
    let options = HtmlReportOptions {
        root,
        output: Some(output.canonicalize()?.join("graph")),
    };
    let runtime = athanor_runtime_defaults::production();
    match project_html_report_with_composition(options, &runtime).await {
        Ok(report) => Ok(report.output_dir.join("index.html")),
        Err(error) => {
            // Remove only our empty directory. Never recursively delete a path
            // that might now contain files belonging to the operator.
            if let Err(cleanup) = fs::remove_dir(&output) {
                return Err(error.context(format!(
                    "Could not remove the incomplete output {}: {cleanup}",
                    output.display()
                )));
            }
            Err(error)
        }
    }
}
