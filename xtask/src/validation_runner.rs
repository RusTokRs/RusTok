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

pub(crate) const DISPOSABLE_POSTGRES_URL_ENV: &str = "RUSTOK_XTASK_DISPOSABLE_POSTGRES_URL";

pub(crate) fn run_exact_library_case(command: &ModuleCommandPreview, case: &str) -> Result<()> {
    run_exact_case(command, case, None)
}

pub(crate) fn run_exact_database_case(
    command: &ModuleCommandPreview,
    database: &ModuleDatabaseCasePreview,
) -> Result<()> {
    let url = disposable_postgres_url()?;
    let parsed = validate_disposable_postgres_url(&url)?;
    run_exact_case(
        command,
        &database.case,
        Some((&database.fixture.owner_url_env, &url, parsed.password())),
    )
}

pub(crate) fn disposable_postgres_url() -> Result<String> {
    let url = std::env::var(DISPOSABLE_POSTGRES_URL_ENV).with_context(|| {
        format!(
            "Set {DISPOSABLE_POSTGRES_URL_ENV} explicitly to a disposable local PostgreSQL server"
        )
    })?;
    validate_disposable_postgres_url(&url)?;
    Ok(url)
}

fn validate_disposable_postgres_url(value: &str) -> Result<url::Url> {
    let parsed = url::Url::parse(value)
        .map_err(|_| anyhow::anyhow!("Invalid disposable PostgreSQL fixture URL"))?;
    anyhow::ensure!(
        matches!(parsed.scheme(), "postgres" | "postgresql")
            && matches!(
                parsed.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
            )
            && parsed.path() == "/postgres"
            && !parsed.username().is_empty()
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "Disposable PostgreSQL fixture requires an explicit loopback postgres control database without URL overrides"
    );
    Ok(parsed)
}

pub(crate) fn exact_output(
    command: &ModuleCommandPreview,
    database: Option<(&str, &str)>,
) -> Result<std::process::Output> {
    let program = command
        .argv
        .first()
        .with_context(|| format!("Command '{}' has empty argv", command.label))?;
    let mut child = Command::new(program);
    child
        .args(&command.argv[1..])
        .current_dir(workspace_root())
        .env_remove("DATABASE_URL")
        .env_remove(DISPOSABLE_POSTGRES_URL_ENV);
    if let Some((owner_env, url)) = database {
        child.env(owner_env, url);
    }
    child
        .output()
        .with_context(|| format!("Failed to launch '{}'", command.argv.join(" ")))
}

fn run_exact_case(
    command: &ModuleCommandPreview,
    case: &str,
    database: Option<(&str, &str, Option<&str>)>,
) -> Result<()> {
    let output = exact_output(command, database.map(|(name, url, _)| (name, url)))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    // The fixture URL is not a command argument or serialized plan field.
    // Redact it and its password if a child emits either in diagnostic output.
    if let Some((_, url, password)) = database {
        let redact = |value: &str| {
            let value = value.replace(url, "[redacted PostgreSQL fixture URL]");
            match password.filter(|password| !password.is_empty()) {
                Some(password) => value.replace(password, "[redacted]"),
                None => value,
            }
        };
        print!("{}", redact(&stdout));
        eprint!("{}", redact(&stderr));
    } else {
        print!("{stdout}");
        eprint!("{stderr}");
    }
    anyhow::ensure!(
        output.status.success(),
        "Exact owner case '{case}' failed: {}",
        output.status
    );
    verify_exact_library_result(&stdout, case)
}

pub(crate) fn verify_exact_library_result(stdout: &str, case: &str) -> Result<()> {
    let expected = format!("test {case} ... ok");
    anyhow::ensure!(
        stdout
            .lines()
            .filter(|line| line.starts_with("test ") && !line.starts_with("test result:"))
            .eq([expected.as_str()])
            && stdout
                .lines()
                .filter(|line| line.starts_with("test result:"))
                .count()
                == 1
            && stdout
                .lines()
                .any(|line| line.starts_with("test result: ok. 1 passed; 0 failed; 0 ignored;")),
        "Exact owner case '{case}' did not execute exactly one passing test"
    );
    Ok(())
}

#[cfg(test)]
mod exact_library_tests {
    use super::*;

    #[test]
    fn disposable_postgres_url_refuses_runtime_and_redirected_targets() {
        for url in [
            "postgres://fixture:secret@127.0.0.1:5432/postgres",
            "postgresql://fixture:secret@localhost/postgres",
        ] {
            assert!(validate_disposable_postgres_url(url).is_ok());
        }
        for url in [
            "postgres://fixture:secret@production.example/postgres",
            "postgres://fixture:secret@localhost/rustok",
            "postgres://fixture:secret@localhost/postgres?dbname=rustok",
            "sqlite::memory:",
        ] {
            let error = validate_disposable_postgres_url(url).unwrap_err();
            assert!(!error.to_string().contains("secret"));
        }
    }

    #[test]
    fn exact_library_result_refuses_empty_ignored_and_multiple_results() {
        let case = "module::tests::case";
        let valid =
            "test module::tests::case ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;";
        assert!(verify_exact_library_result(valid, case).is_ok());
        assert!(verify_exact_library_result(&format!("{valid}\n{valid}"), case).is_err());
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
