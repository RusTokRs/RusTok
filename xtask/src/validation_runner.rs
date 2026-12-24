use super::*;

pub(crate) fn run_command(command: &ModuleCommandPreview) -> Result<()> {
    let program = command
        .argv
        .first()
        .with_context(|| format!("Command '{}' has empty argv", command.label))?;
    let status = Command::new(program)
        .args(&command.argv[1..])
        .current_dir(workspace_root())
        .status()
        .with_context(|| format!("Failed to launch '{}'", command.argv.join(" ")))?;
    if !status.success() {
        anyhow::bail!(
            "Command '{}' failed with status {}",
            command.argv.join(" "),
            status
        );
    }
    Ok(())
}
