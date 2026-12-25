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

pub(crate) fn run_exact_library_case(command: &ModuleCommandPreview, case: &str) -> Result<()> {
    let program = command
        .argv
        .first()
        .with_context(|| format!("Command '{}' has empty argv", command.label))?;
    let output = Command::new(program)
        .args(&command.argv[1..])
        .current_dir(workspace_root())
        .output()
        .with_context(|| format!("Failed to launch '{}'", command.argv.join(" ")))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    print!("{stdout}");
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    anyhow::ensure!(
        output.status.success(),
        "Exact library case '{case}' failed: {}",
        output.status
    );
    verify_exact_library_result(&stdout, case)
}

fn verify_exact_library_result(stdout: &str, case: &str) -> Result<()> {
    let expected = format!("test {case} ... ok");
    anyhow::ensure!(
        stdout.lines().any(|line| line == expected)
            && stdout
                .lines()
                .any(|line| line.starts_with("test result: ok. 1 passed; 0 failed; 0 ignored;")),
        "Exact library case '{case}' did not execute exactly one passing test"
    );
    Ok(())
}

#[cfg(test)]
mod exact_library_tests {
    use super::*;

    #[test]
    fn exact_library_result_refuses_empty_ignored_and_multiple_results() {
        let case = "module::tests::case";
        let valid =
            "test module::tests::case ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;";
        assert!(verify_exact_library_result(valid, case).is_ok());
        for invalid in [
            "test result: ok. 0 passed; 0 failed; 0 ignored;",
            "test module::tests::case ... ignored\ntest result: ok. 0 passed; 0 failed; 1 ignored;",
            "test module::tests::case ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored;",
            "test module::tests::other ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;",
        ] {
            assert!(verify_exact_library_result(invalid, case).is_err());
        }
    }
}
