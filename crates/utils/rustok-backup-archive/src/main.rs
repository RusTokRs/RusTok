use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::File,
    io::{self, BufReader, Write},
    path::Path,
};

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (manifest, outcome) = match args.as_slice() {
        [command, path] if command == "verify" => {
            let file = File::open(path).context("open archive")?;
            ensure!(file.metadata()?.is_file(), "archive must be a regular file");
            (
                rustok_backup_archive::verify(BufReader::new(file))?,
                "Integrity verified",
            )
        }
        [command, staging, destination] if command == "pack" => (
            rustok_backup_archive::pack(Path::new(staging), Path::new(destination))?,
            "Archive written and verified",
        ),
        _ => bail!(
            "usage: rustok-backup-archive verify <archive.tar> | pack <staging-dir> <archive.tar>"
        ),
    };
    writeln!(
        io::stdout().lock(),
        "{outcome}: PostgreSQL dump and {} Storage objects",
        manifest.objects.len()
    )?;
    Ok(())
}
