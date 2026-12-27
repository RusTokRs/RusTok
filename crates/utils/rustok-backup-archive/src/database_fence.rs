//! Scoped PostgreSQL table-write fence for an already admitted capture.
//! It is not a fleet, DDL, sequence, large-object or external Storage fence.

use anyhow::{Context, Result, ensure};
use rustok_backup::CaptureSource;
use serde::Deserialize;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

const MAX_RESPONSE_BYTES: u64 = 128 * 1024;

// The same dedicated session retains all transaction-scoped locks until
// explicitly released. Quote names inside PostgreSQL, never interpolate them
// into a shell or construct SQL from an untrusted string.
const ACQUIRE: &str = r#"
BEGIN;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '30s';
SET LOCAL idle_in_transaction_session_timeout = '15min';
DO $fence$
DECLARE relation record;
BEGIN
  IF (SELECT count(*) FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
      WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' AND c.relkind IN ('r','p','m','f')) > 4096 THEN
    RAISE EXCEPTION 'Backup table fence exceeds relation count limit';
  END IF;
  IF EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
      WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' AND c.relkind='f') THEN
    RAISE EXCEPTION 'Backup table fence does not cover foreign tables';
  END IF;
  FOR relation IN
    SELECT n.nspname, c.relname FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
    WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' AND c.relkind IN ('r','p','m')
    ORDER BY c.oid
  LOOP
    EXECUTE pg_catalog.format('LOCK TABLE ONLY %I.%I IN SHARE MODE',relation.nspname,relation.relname);
  END LOOP;
END;
$fence$;
"#;

const OBSERVE: &str = r#"
WITH relations AS (
 SELECT c.oid,c.relkind FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
 WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' AND c.relkind IN ('r','p','m','f')
 ORDER BY c.oid LIMIT 4097
), db AS (
 SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database()
)
SELECT json_build_object(
 'source',json_build_object('database',current_database(),'identity',json_build_object('system_identifier',system_identifier::text,'database_oid',(SELECT oid::bigint FROM db))),
 'relation_oids',(SELECT COALESCE(json_agg(oid::bigint ORDER BY oid),'[]'::json) FROM relations),
 'all_locked',NOT EXISTS(
     SELECT 1 FROM relations r WHERE r.relkind='f' OR NOT EXISTS (
         SELECT 1 FROM pg_catalog.pg_locks l WHERE l.pid=pg_catalog.pg_backend_pid()
        AND l.locktype='relation' AND l.database=(SELECT oid FROM db)
        AND l.relation=r.oid AND l.mode='ShareLock' AND l.granted
     )
 )
) FROM pg_catalog.pg_control_system() WHERE NOT pg_catalog.pg_is_in_recovery();
"#;

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Observation {
    source: CaptureSource,
    relation_oids: Vec<u32>,
    all_locked: bool,
}

/// Owns a live transaction and never transfers its authority to another
/// session. Dropping the guard terminates its private psql session; there
/// are no persistent privilege or database configuration changes.
pub(super) struct DatabaseWriteFence {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    initial: Option<Observation>,
}

impl DatabaseWriteFence {
    pub(super) fn acquire(source: &CaptureSource) -> Result<Self> {
        Self::acquire_with_command(Command::new("psql"), source)
    }

    fn spawn_session(mut command: Command) -> Result<Self> {
        let mut child = command
            .env("PGCONNECT_TIMEOUT", "5")
            .args(["-XqAt", "--no-password", "--set=ON_ERROR_STOP=1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("start isolated table-fence PostgreSQL session")?;
        let input = child.stdin.take().context("missing table-fence input")?;
        let output = BufReader::new(child.stdout.take().context("missing table-fence output")?);
        Ok(Self {
            child,
            input,
            output,
            initial: None,
        })
    }

    fn acquire_with_command(command: Command, source: &CaptureSource) -> Result<Self> {
        let mut fence = Self::spawn_session(command)?;
        fence.send("SET statement_timeout='15s'; SET lock_timeout='5s';")?;
        // Verify the physical identity before taking any write-blocking locks.
        let before = fence.observe()?;
        ensure!(
            before.source == *source,
            "table-fence source identity changed"
        );
        fence.send(ACQUIRE)?;
        let observed = fence.observe()?;
        ensure!(
            observed.source == *source
                && observed.all_locked
                && !observed.relation_oids.is_empty()
                && observed.relation_oids.len() <= 4096,
            "could not establish all source table locks"
        );
        fence.initial = Some(observed);
        Ok(fence)
    }

    fn send(&mut self, sql: &str) -> Result<()> {
        ensure!(
            self.child.try_wait()?.is_none(),
            "table-fence session exited"
        );
        writeln!(self.input, "{sql}")?;
        self.input.flush()?;
        Ok(())
    }

    fn read_response(&mut self) -> Result<String> {
        let mut line = String::new();
        let len = (&mut self.output)
            .take(MAX_RESPONSE_BYTES + 1)
            .read_line(&mut line)?;
        ensure!(
            len > 0 && len as u64 <= MAX_RESPONSE_BYTES && line.ends_with('\n'),
            "table-fence session did not return bounded evidence"
        );
        Ok(line)
    }

    fn observe(&mut self) -> Result<Observation> {
        self.send(OBSERVE)?;
        let response = self.read_response()?;
        Ok(serde_json::from_str(&response).context("invalid table-fence observation")?)
    }

    pub(super) fn verify_held(&mut self) -> Result<()> {
        let observed = self.observe()?;
        ensure!(
            self.initial.as_ref() == Some(&observed),
            "source table roster or fence changed during capture"
        );
        Ok(())
    }

    pub(super) fn release(mut self) -> Result<()> {
        self.verify_held()?;
        self.send("ROLLBACK; SELECT 'released';")?;
        ensure!(
            self.read_response()?.trim() == "released",
            "table-fence release not confirmed"
        );
        Ok(())
    }
}

impl Drop for DatabaseWriteFence {
    fn drop(&mut self) {
        // Even on capture failure, connection exit rolls back only the
        // fence transaction; no application data or grants were modified.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source_command() -> Command {
        let mut cmd = Command::new("psql");
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("PGHOST", "127.0.0.1")
            .env("PGPORT", "5432")
            .env("PGUSER", "forward_backup")
            .env("PGPASSWORD", "backup-fixture-only")
            .env("PGDATABASE", "forward_source");
        cmd
    }

    fn sql(query: &str) -> std::process::Output {
        source_command()
            .args([
                "-XqAt",
                "--no-password",
                "--set=ON_ERROR_STOP=1",
                "--command",
                query,
            ])
            .output()
            .unwrap()
    }

    #[test]
    #[ignore = "requires disposable forward and scheduled capture fixtures"]
    fn table_fence_blocks_independent_writer_and_releases_on_exit() {
        assert_eq!(
            std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
            Ok("1")
        );
        assert_eq!(std::env::var("CI").as_deref(), Ok("true"));
        let observed = sql(OBSERVE);
        assert!(observed.status.success());
        let source = serde_json::from_slice::<Observation>(&observed.stdout)
            .unwrap()
            .source;
        let mut existing_writer = DatabaseWriteFence::spawn_session(source_command()).unwrap();
        existing_writer
            .send("BEGIN; LOCK TABLE business_notes IN ROW EXCLUSIVE MODE; SELECT 'held';")
            .unwrap();
        assert_eq!(existing_writer.read_response().unwrap().trim(), "held");
        assert!(DatabaseWriteFence::acquire_with_command(source_command(), &source).is_err());
        drop(existing_writer);
        // The failed acquisition must have released any earlier locks.
        assert!(
            sql("SET lock_timeout='2s'; BEGIN; UPDATE business_notes SET note=note; ROLLBACK;")
                .status
                .success()
        );
        let mut fence =
            DatabaseWriteFence::acquire_with_command(source_command(), &source).unwrap();
        let reader = sql("SELECT count(*) FROM business_notes");
        assert!(reader.status.success());
        let writer =
            sql("SET lock_timeout='2s'; BEGIN; UPDATE business_notes SET note=note; ROLLBACK;");
        assert!(!writer.status.success());
        assert!(String::from_utf8_lossy(&writer.stderr).contains("lock timeout"));
        fence.verify_held().unwrap();
        fence.release().unwrap();
        assert!(
            sql("SET lock_timeout='2s'; BEGIN; UPDATE business_notes SET note=note; ROLLBACK;")
                .status
                .success()
        );
        let mut fence =
            DatabaseWriteFence::acquire_with_command(source_command(), &source).unwrap();
        fence.child.kill().unwrap();
        fence.child.wait().unwrap();
        assert!(fence.verify_held().is_err());
        drop(fence);
        assert!(
            sql("SET lock_timeout='2s'; BEGIN; UPDATE business_notes SET note=note; ROLLBACK;")
                .status
                .success()
        );
    }
}
