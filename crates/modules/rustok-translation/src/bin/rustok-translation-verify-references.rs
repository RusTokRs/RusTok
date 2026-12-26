//! Offline owner diagnostic. No Translation jobs or expiry callbacks run.
use rustok_storage::{LocalStorageConfig, StorageRuntime};
use std::{
    error::Error,
    io::{self, Write},
    path::PathBuf,
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

async fn run() -> Result<bool> {
    let args = std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| io::Error::other("command arguments must be UTF-8"))
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [drained, tenant_flag, tenant, root_flag, root] = args.as_slice() else {
        return Err(io::Error::other("usage: rustok-translation-verify-references --writers-drained --tenant-id <uuid> --storage-root <existing-root>").into());
    };
    if drained != "--writers-drained"
        || tenant_flag != "--tenant-id"
        || root_flag != "--storage-root"
    {
        return Err(io::Error::other(
            "explicit drained writers, tenant and existing Local Storage root required",
        )
        .into());
    }
    let tenant = Uuid::parse_str(tenant)?;
    if tenant.is_nil() {
        return Err(io::Error::other("nil tenant is not a scope").into());
    }
    let root = PathBuf::from(root).components().collect::<PathBuf>();
    let meta = std::fs::symlink_metadata(&root)
        .map_err(|_| io::Error::other("existing Local Storage root required"))?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(io::Error::other("existing real Local Storage directory required").into());
    }
    let base_dir = root
        .to_str()
        .ok_or_else(|| io::Error::other("Local Storage path must be UTF-8"))?;
    let url =
        std::env::var("DATABASE_URL").map_err(|_| io::Error::other("DATABASE_URL required"))?;
    let db = sea_orm::Database::connect(url)
        .await
        .map_err(|_| io::Error::other("unable to open selected database"))?;
    let storage = StorageRuntime::local_async(&LocalStorageConfig {
        base_dir: base_dir.to_owned(),
        base_url: String::new(),
        fsync: false,
    })
    .await
    .map_err(|_| io::Error::other("unable to open existing Local Storage"))?;
    let observation =
        rustok_translation::verify_interchange_storage_references(&db, &storage, tenant).await;
    db.close()
        .await
        .map_err(|_| io::Error::other("unable to close selected database"))?;
    let report =
        observation.map_err(|_| io::Error::other("reference observation did not complete"))?;
    writeln!(
        io::stdout().lock(),
        "{}",
        serde_json::to_string_pretty(&report)?
    )?;
    Ok(report.references_match)
}

#[tokio::main]
async fn main() {
    match run().await {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(error) => {
            writeln!(
                io::stderr().lock(),
                "Translation reference verification failed: {error}"
            )
            .unwrap_or_else(|_| std::process::exit(1));
            std::process::exit(1);
        }
    }
}
