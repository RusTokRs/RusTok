use crate::stage_verified;
use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub struct DatabaseRestore {
    pub database: String,
    pub staging: PathBuf,
}

/// Import a trusted dump only on an operator-isolated PostgreSQL instance.
/// Never selects an existing restore database, applies grants from the source,
/// activates RusTok, or touches a Storage provider.
pub fn restore_database(reader: impl Read, private_parent: &Path) -> Result<DatabaseRestore> {
    let host = std::env::var("PGHOST")
        .context("set PGHOST explicitly to the isolated PostgreSQL instance")?;
    ensure!(
        !host.trim().is_empty() && !host.contains(','),
        "PGHOST must contain one explicit host"
    );
    let maintenance =
        std::env::var("PGDATABASE").context("set PGDATABASE to the maintenance database name")?;
    ensure!(
        plain_identifier(&maintenance),
        "PGDATABASE must be a plain maintenance database name"
    );

    let (staged, manifest) = stage_verified(reader, private_parent)?;
    let database = staged
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("rustok-restore-"))
        .map(|suffix| format!("rustok_restore_{}", suffix.to_ascii_lowercase()))
        .filter(|name| plain_identifier(name))
        .context("generate restore database name")?;

    let status = psql(&host, &maintenance)
        .args(["-At", "--command=SELECT current_setting('server_version_num'), (SELECT rolsuper FROM pg_roles WHERE rolname = session_user)"])
        .stderr(Stdio::inherit())
        .output()
        .context("query PostgreSQL target with psql")?;
    ensure!(status.status.success(), "psql failed: {}", status.status);
    let (version, superuser) = std::str::from_utf8(&status.stdout)?
        .trim()
        .split_once('|')
        .context("invalid PostgreSQL target metadata")?;
    ensure!(
        superuser == "f",
        "use a non-superuser role with CREATEDB for restore"
    );
    let major = version
        .parse::<u32>()
        .context("invalid PostgreSQL server_version_num")?
        / 10_000;
    ensure!(
        major == u32::from(manifest.postgres_major),
        "archive requires PostgreSQL {}, target reports {major}",
        manifest.postgres_major
    );

    // The generated name is checked before becoming SQL. Keep the new
    // database closed until the default PUBLIC CONNECT grant is revoked.
    let creation = psql(&host, &maintenance)
        .arg(format!("--command=CREATE DATABASE {database} TEMPLATE template0 ALLOW_CONNECTIONS false"))
        .arg(format!("--command=BEGIN; REVOKE CONNECT ON DATABASE {database} FROM PUBLIC; ALTER DATABASE {database} ALLOW_CONNECTIONS true; COMMIT"))
        .stdout(Stdio::null())
        .status()
        .with_context(|| format!("create isolated database {database}"))?;
    ensure!(
        creation.success(),
        "could not prepare new database {database}: {creation}"
    );

    let imported = postgres_tool("pg_restore", &host)
        .args([
            "--no-password",
            "--exit-on-error",
            "--single-transaction",
            "--no-owner",
            "--no-privileges",
        ])
        .arg(format!("--dbname={database}"))
        .arg(staged.path().join("postgres.dump"))
        .stdin(Stdio::null())
        .status()
        .with_context(|| format!("run pg_restore for new database {database}"))?;
    ensure!(
        imported.success(),
        "import into {database} failed: {imported}; inspect or remove that database manually"
    );

    let restored_journal = crate::journal::observe(psql(&host, &database))
        .with_context(|| format!("verify migration journal in isolated database {database}; inspect or remove it manually"))?;
    ensure!(
        restored_journal == manifest.migration_journal,
        "migration journal mismatch in isolated database {database}; inspect or remove it manually"
    );
    Ok(DatabaseRestore {
        database,
        staging: staged.keep(),
    })
}

fn postgres_tool(program: &str, host: &str) -> Command {
    let mut command = Command::new(program);
    command
        .arg("--host")
        .arg(host)
        .env_remove("PGHOSTADDR")
        .env_remove("PGSERVICE");
    command
}

fn psql(host: &str, maintenance: &str) -> Command {
    let mut command = postgres_tool("psql", host);
    command
        .args(["-X", "--no-password", "--set=ON_ERROR_STOP=1"])
        .arg(format!("--dbname={maintenance}"))
        .stdin(Stdio::null());
    command
}

fn plain_identifier(name: &str) -> bool {
    name.len() <= 63
        && name
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::plain_identifier;

    #[test]
    fn rejects_connection_strings_and_sql_in_database_names() {
        assert!(plain_identifier("postgres"));
        assert!(plain_identifier("rustok_restore_a8x3"));
        assert!(!plain_identifier("postgresql://another-host/db"));
        assert!(!plain_identifier("host=elsewhere dbname=prod"));
        assert!(!plain_identifier("foo; DROP DATABASE postgres"));
        assert!(!plain_identifier(&"a".repeat(64)));
    }
}
