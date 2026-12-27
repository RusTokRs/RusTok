//! Deployment-owned external native worker launcher. Native admission is
//! returned as JSON; no installation or serving state is changed here.
use rustok_static_distribution_worker::{NativeRemoteLauncherConfig, run_native_remote_launcher};
use std::path::PathBuf;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--config")) {
        return Err("expected --config".into());
    }
    let path = PathBuf::from(args.next().ok_or("missing absolute launcher config path")?);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--config-digest")) {
        return Err("expected --config-digest".into());
    }
    let digest = args
        .next()
        .ok_or("missing launcher config digest")?
        .into_string()
        .map_err(|_| "launcher config digest must be UTF-8")?;
    if args.next().is_some() {
        return Err("unexpected native worker argument".into());
    }
    let config = NativeRemoteLauncherConfig::load(&path, &digest)?;
    let admitted = run_native_remote_launcher(config).await?;
    println!("{}", serde_json::to_string(&admitted)?);
    Ok(())
}
