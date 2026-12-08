//! Prints the Cargo feature selection used by the native release build scripts.

use std::{
    error::Error,
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::Path,
};

use rustok_manifest::{load_modules_manifest, validate_modules_manifest};

fn main() -> Result<(), Box<dyn Error>> {
    let features = features(&std::env::args_os().skip(1).collect::<Vec<_>>())?;
    writeln!(io::stdout().lock(), "{}", features.join(","))?;
    Ok(())
}

fn features(args: &[OsString]) -> Result<Vec<String>, Box<dyn Error>> {
    let (manifest, server_cargo) = match args {
        [surface, manifest] if surface == OsStr::new("admin") => (manifest, None),
        [surface, manifest, cargo] if surface == OsStr::new("server") => (manifest, Some(cargo)),
        _ => return Err(
            "usage: rustok-release-composition admin <modules.toml> | server <modules.toml> <server Cargo.toml>"
                .into(),
        ),
    };
    let manifest = load_modules_manifest(Path::new(manifest))?;
    validate_modules_manifest(&manifest)?;
    let blog_installed = manifest.modules.contains_key("blog");

    if let Some(server_cargo) = server_cargo {
        return server_features(&std::fs::read_to_string(server_cargo)?, blog_installed);
    }

    let mut features = vec!["hydrate".into()];
    if blog_installed {
        features.push("ui-blog".into());
    }
    Ok(features)
}

fn server_features(content: &str, blog_installed: bool) -> Result<Vec<String>, Box<dyn Error>> {
    #[derive(serde::Deserialize)]
    struct CargoManifest {
        features: CargoFeatures,
    }
    #[derive(serde::Deserialize)]
    struct CargoFeatures {
        default: Vec<String>,
    }
    let mut features = toml::from_str::<CargoManifest>(content)?.features.default;
    if !features.iter().any(|feature| feature == "mod-blog") {
        return Err("server default feature list must explicitly contain mod-blog".into());
    }
    features.retain(|feature| feature != "mod-blog" || blog_installed);
    Ok(features)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_preserves_every_server_default_except_the_uninstalled_pilot() {
        let defaults =
            "[features]\ndefault = [\"embed-admin\", \"mod-blog\", \"embed-storefront\"]";
        assert_eq!(
            server_features(defaults, true).unwrap(),
            ["embed-admin", "mod-blog", "embed-storefront"]
        );
        assert_eq!(
            server_features(defaults, false).unwrap(),
            ["embed-admin", "embed-storefront"]
        );
        assert!(server_features("[features]\ndefault = [\"embed-admin\"]", true).is_err());
    }
}
