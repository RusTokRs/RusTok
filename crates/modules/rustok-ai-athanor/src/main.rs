//! Local, operator-only access to an already indexed Athanor project.
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
};

use anyhow::{Context, Result, bail};
use athanor_app::{HtmlReportOptions, project_html_report_with_composition};

const USAGE: &str = "Usage: rustok-athanor <indexed-project> <new-private-output-directory>";

#[tokio::main]
async fn main() -> Result<()> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => writeln!(io::stdout(), "{USAGE}")?,
        [root, output] => {
            let index = render(root.into(), output.into()).await?;
            writeln!(io::stdout(), "{}", index.display())?;
        }
        _ => bail!("{USAGE}"),
    }
    Ok(())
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
