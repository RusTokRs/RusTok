use std::{fs, path::Path, process::Command};

use anyhow::Result;
use athanor_app::{IndexOptions, index_project_with_composition};

fn viewer(project: &Path, output: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rustok-athanor"));
    command.args([project, output]);
    command
}

#[tokio::test]
async fn graph_uses_a_real_snapshot_and_never_overwrites_a_report() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    let output = dir.path().join("private");
    fs::create_dir(&project)?;
    fs::write(
        project.join("README.md"),
        "# Example\n\n[Details](details.md)\n",
    )?;
    fs::write(
        project.join("details.md"),
        "# Details\n\nExample content.\n",
    )?;
    let runtime = athanor_runtime_defaults::production();
    index_project_with_composition(
        IndexOptions {
            root: project.clone(),
            validation_report: None,
            validation_result: None,
            validate_only: false,
        },
        &runtime,
    )
    .await?;

    let result = viewer(&project, &output).output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let index = output.canonicalize()?.join("graph/index.html");
    assert_eq!(
        String::from_utf8(result.stdout)?.trim(),
        index.to_string_lossy()
    );
    let html = fs::read_to_string(&index)?;
    assert!(html.contains("canonical-graph-data"));
    assert!(html.contains("graph-search"));
    assert!(html.contains("details.md"));
    assert!(output.join("graph/manifest.json").is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(output.metadata()?.permissions().mode() & 0o077, 0);
    }
    assert!(!viewer(&project, &output).output()?.status.success());
    assert_eq!(fs::read_to_string(index)?, html);
    Ok(())
}

#[test]
fn an_unindexed_project_does_not_create_an_index_or_keep_empty_output() -> Result<()> {
    let root = tempfile::tempdir()?;
    let output = root.path().join("report");
    let result = viewer(root.path(), &output).output()?;
    assert!(!result.status.success());
    assert!(String::from_utf8(result.stderr)?.contains("no canonical snapshot"));
    assert!(!output.exists());
    assert!(!root.path().join(".athanor").exists());
    Ok(())
}
