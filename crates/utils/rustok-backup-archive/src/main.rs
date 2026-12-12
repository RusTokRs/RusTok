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
        [command, path, parent] if command == "stage-restore" => {
            let staged = rustok_backup_archive::stage_restore(
                open_archive(Path::new(path))?,
                Path::new(parent),
            )?;
            writeln!(io::stdout().lock(), "{}", staged.display())?;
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
            "usage: rustok-backup-archive verify <archive.tar> | stage-restore <archive.tar> <private-parent> | pack <staging-dir> <archive.tar> | capture --writers-drained <storage-staging-dir> <archive.tar>"
        ),
    };
    writeln!(
        io::stdout().lock(),
        "{outcome}: PostgreSQL dump and {} Storage objects",
        manifest.objects.len()
    )?;
    Ok(())
}
