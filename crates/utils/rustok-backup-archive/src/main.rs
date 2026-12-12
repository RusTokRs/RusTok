use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{self, BufReader, Write},
};

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    ensure!(
        args.next().as_deref() == Some("verify".as_ref()),
        "usage: rustok-backup-archive verify <archive.tar>"
    );
    let path = args.next().context("expected an archive file")?;
    ensure!(args.next().is_none(), "expected exactly one archive file");
    let file = File::open(path).context("open archive")?;
    ensure!(file.metadata()?.is_file(), "archive must be a regular file");
    let manifest = rustok_backup_archive::verify(BufReader::new(file))?;
    writeln!(
        io::stdout().lock(),
        "Integrity verified: PostgreSQL dump and {} Storage objects",
        manifest.objects.len()
    )?;
    Ok(())
}
