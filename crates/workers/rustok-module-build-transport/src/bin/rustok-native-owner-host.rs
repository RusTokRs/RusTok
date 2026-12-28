//! Trusted native owner endpoint or explicit deployment authorization command.
//! The standalone external worker does not build this feature or connect to DB.
use rustok_module_build_transport::native_owner::launcher::{
    NativeOwnerAuthorizationConfig, NativeOwnerHostConfig, NativeOwnerInstallConfig,
    run_native_owner_authorization, run_native_owner_install_materialize,
    run_native_owner_install_preflight, run_native_owner_install_prepare_local,
    run_native_owner_install_probe, run_native_owner_install_stage,
    run_native_owner_install_verify_bootstrap, run_native_owner_install_verify_imported_bootstrap,
    serve_native_owner_host,
};
use std::{ffi::OsStr, path::PathBuf};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let action = args.next().ok_or(
        "expected serve, authorize, prepare-install, stage-install, materialize-install, probe-install, prepare-local-install, verify-bootstrap-install or verify-imported-bootstrap-install",
    )?;
    if args.next().as_deref() != Some(OsStr::new("--config")) {
        return Err("expected --config".into());
    }
    let path = PathBuf::from(args.next().ok_or("missing absolute config path")?);
    if args.next().as_deref() != Some(OsStr::new("--config-digest")) {
        return Err("expected --config-digest".into());
    }
    let digest = args
        .next()
        .ok_or("missing config digest")?
        .into_string()
        .map_err(|_| "config digest must be UTF-8")?;
    let root = if action == "stage-install"
        || action == "materialize-install"
        || action == "probe-install"
        || action == "prepare-local-install"
        || action == "verify-bootstrap-install"
        || action == "verify-imported-bootstrap-install"
    {
        if args.next().as_deref() != Some(OsStr::new("--instance-root")) {
            return Err("expected --instance-root".into());
        }
        let root = PathBuf::from(args.next().ok_or("missing instance root")?);
        if !root.is_absolute() {
            return Err("instance root must be absolute".into());
        }
        Some(root)
    } else {
        None
    };
    if args.next().is_some() {
        return Err("unexpected native owner argument".into());
    }
    if action == "serve" {
        serve_native_owner_host(NativeOwnerHostConfig::load(&path, &digest)?).await?;
    } else if action == "authorize" {
        run_native_owner_authorization(NativeOwnerAuthorizationConfig::load(&path, &digest)?)
            .await?;
        println!("native owner authorization command applied");
    } else if action == "prepare-install" {
        let binding =
            run_native_owner_install_preflight(NativeOwnerInstallConfig::load(&path, &digest)?)
                .await?;
        println!("{}", serde_json::to_string(&binding)?);
    } else if let Some(root) = root {
        let config = NativeOwnerInstallConfig::load(&path, &digest)?;
        if action == "materialize-install" {
            let receipts = run_native_owner_install_materialize(config, &root).await?;
            println!("{}", serde_json::to_string(&receipts)?);
        } else if action == "prepare-local-install" {
            let prepared = run_native_owner_install_prepare_local(config, &root).await?;
            println!("{}", serde_json::to_string(&prepared)?);
        } else if action == "verify-bootstrap-install" {
            let digest = run_native_owner_install_verify_bootstrap(config, &root).await?;
            println!("{}", serde_json::to_string(&digest)?);
        } else if action == "verify-imported-bootstrap-install" {
            let binding = run_native_owner_install_verify_imported_bootstrap(config, &root).await?;
            println!("{}", serde_json::to_string(&binding)?);
        } else if action == "probe-install" {
            let response = run_native_owner_install_probe(config, &root).await?;
            println!("{}", serde_json::to_string(&response)?);
        } else {
            let binding = run_native_owner_install_stage(config, &root).await?;
            println!("{}", serde_json::to_string(&binding)?);
        }
    } else {
        return Err(
            "expected serve, authorize, prepare-install, stage-install, materialize-install, probe-install, prepare-local-install, verify-bootstrap-install or verify-imported-bootstrap-install"
                .into(),
        );
    }
    Ok(())
}
