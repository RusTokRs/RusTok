use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::File,
    io::{self, BufReader, Write},
    path::Path,
};

fn open_archive(path: &Path) -> Result<BufReader<File>> {
    let file = File::open(path).context("open archive")?;
    ensure!(file.metadata()?.is_file(), "archive must be a regular file");
    Ok(BufReader::new(file))
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (manifest, outcome) = match args.as_slice() {
        [command, path] if command == "verify" => (
            rustok_backup_archive::verify(open_archive(Path::new(path))?)?,
            "Integrity verified",
        ),
        [command, path, target] if command == "preview-restore" => {
            let manifest = rustok_backup_archive::verify(open_archive(Path::new(path))?)?;
            let target = rustok_backup_archive::CompositionPassport::read(Path::new(target))?;
            let report =
                rustok_backup_archive::preview_composition(&manifest.composition, &target)?;
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::to_string_pretty(&report)?
            )?;
            return Ok(());
        }
        [command, path, parent] if command == "stage-restore" => {
            let staged = rustok_backup_archive::stage_restore(
                open_archive(Path::new(path))?,
                Path::new(parent),
            )?;
            writeln!(io::stdout().lock(), "{}", staged.display())?;
            return Ok(());
        }
        [command, isolated, trusted, path, parent]
            if command == "restore-db"
                && isolated == "--isolated-target"
                && trusted == "--trusted-archive" =>
        {
            let result = rustok_backup_archive::restore_database(
                open_archive(Path::new(path))?,
                Path::new(parent),
            )?;
            writeln!(
                io::stdout().lock(),
                "Database: {}\nStaging: {}",
                result.database,
                result.staging.display()
            )?;
            return Ok(());
        }
        [command, path, parent] if command == "restore-local-storage" => {
            let storage = rustok_backup_archive::restore_local_storage(
                open_archive(Path::new(path))?,
                Path::new(parent),
            )?;
            writeln!(io::stdout().lock(), "{}", storage.display())?;
            return Ok(());
        }
        [command, staging, destination] if command == "pack" => (
            rustok_backup_archive::pack(Path::new(staging), Path::new(destination))?,
            "Archive written and verified",
        ),
        [command, ack, staging, destination]
            if command == "capture" && ack == "--writers-drained" =>
        {
            (
                rustok_backup_archive::capture_quiesced(
                    Path::new(staging),
                    Path::new(destination),
                )?,
                "Database captured; archive written and verified",
            )
        }
        _ => bail!(
            "usage: rustok-backup-archive verify <archive.tar> | preview-restore <archive.tar> <target-modules.toml> | stage-restore <archive.tar> <private-parent> | restore-db --isolated-target --trusted-archive <archive.tar> <private-parent> | restore-local-storage <archive.tar> <private-parent> | pack <staging-dir> <archive.tar> | capture --writers-drained <storage-staging-dir> <archive.tar>"
        ),
    };
    writeln!(
        io::stdout().lock(),
        "{outcome}: PostgreSQL dump and {} Storage objects",
        manifest.objects.len()
    )?;
    Ok(())
}
