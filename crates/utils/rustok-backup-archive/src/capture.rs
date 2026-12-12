use crate::{
    Manifest,
    pack::{destination_parent, pack_from_dump, read_capture},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

/// Capture PostgreSQL after the operator has fenced writers and staged the
/// corresponding immutable Storage inventory. Does not establish that fence.
pub fn capture_quiesced(storage_staging: &Path, destination: &Path) -> Result<Manifest> {
    ensure!(
        std::env::var_os("PGDATABASE").is_some_and(|value| !value.is_empty()),
        "set PGDATABASE explicitly for capture"
    );
    let capture = read_capture(storage_staging)?;
    match fs::symlink_metadata(destination) {
        Ok(_) => bail!("destination archive already exists"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("inspect destination archive"),
    }
    let temp = tempfile::Builder::new()
        .prefix(".rustok-capture-")
        .tempdir_in(destination_parent(destination))
        .context("create private PostgreSQL staging directory")?;

    let version = Command::new("psql")
        .args([
            "-XAt",
            "--no-password",
            "--set=ON_ERROR_STOP=1",
            "--command=SHOW server_version_num",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .context("query PostgreSQL version with psql")?;
    ensure!(version.status.success(), "psql failed: {}", version.status);
    let version = std::str::from_utf8(&version.stdout)?
        .trim()
        .parse::<u32>()
        .context("invalid PostgreSQL server_version_num")?;
    let major = version / 10_000;
    ensure!(
        major == u32::from(capture.postgres_major),
        "Storage inventory declares PostgreSQL {}, source reports {major}",
        capture.postgres_major
    );

    let dump = temp.path().join("postgres.dump");
    let status = Command::new("pg_dump")
        .args([
            "--no-password",
            "--format=custom",
            "--lock-wait-timeout=30s",
            "--file",
        ])
        .arg(&dump)
        .stdin(Stdio::null())
        .status()
        .context("run pg_dump")?;
    ensure!(status.success(), "pg_dump failed: {status}");
    pack_from_dump(storage_staging, &dump, destination, capture)
}
