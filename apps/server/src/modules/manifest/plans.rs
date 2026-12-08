use super::types::*;
use rustok_build::execution::append_cargo_selection;
use rustok_build::{FrontendArtifactKind, FrontendBuildPlan, FrontendBuildTool};
use rustok_manifest::native_build;
use std::sync::OnceLock;

fn surface_features(
    surface: native_build::LeptosSurface,
    mode: &str,
    manifest: &ModulesManifest,
) -> Vec<String> {
    native_build::leptos_features(surface, mode, |slug| manifest.modules.contains_key(slug))
}

/// Preserve the unmanaged server baseline and let the caller add deployment surfaces.
pub(super) fn server_baseline_features(manifest: &ModulesManifest) -> Vec<String> {
    static DEFAULTS: OnceLock<Vec<String>> = OnceLock::new();
    let defaults = DEFAULTS.get_or_init(|| {
        #[derive(serde::Deserialize)]
        struct CargoManifest {
            features: CargoFeatures,
        }
        #[derive(serde::Deserialize)]
        struct CargoFeatures {
            default: Vec<String>,
        }
        toml::from_str::<CargoManifest>(include_str!("../../../Cargo.toml"))
            .expect("rustok-server Cargo.toml must declare default features")
            .features
            .default
    });
    let mut features =
        native_build::server_features(defaults, |slug| manifest.modules.contains_key(slug))
            .expect("rustok-server Cargo.toml must declare managed module features");
    features.retain(|feature| !matches!(feature.as_str(), "embed-admin" | "embed-storefront"));
    features
}

pub fn admin_frontend_build_plan(
    manifest: &ModulesManifest,
    cargo_profile: &str,
) -> Option<FrontendBuildPlan> {
    let admin_stack = manifest.build.admin.stack.trim().to_ascii_lowercase();
    let requires_leptos_admin = manifest.build.server.embed_admin || admin_stack == "leptos";

    requires_leptos_admin.then(|| {
        let mut command_parts = vec!["trunk".to_string(), "build".to_string()];
        if cargo_profile == "release" {
            command_parts.push("--release".to_string());
        }

        // A standalone Trunk build runs as CSR; an embedded SSR host needs
        // the hydration client paired with the server-side page tree.
        let mode = if manifest.build.server.embed_admin {
            "hydrate"
        } else {
            "csr"
        };
        let cargo_features = surface_features(native_build::LeptosSurface::Admin, mode, manifest);
        append_cargo_selection(&mut command_parts, true, &cargo_features);

        FrontendBuildPlan {
            surface: "admin".to_string(),
            tool: FrontendBuildTool::Trunk,
            package: "rustok-admin".to_string(),
            workspace_path: "apps/admin".to_string(),
            profile: cargo_profile.to_string(),
            target: None,
            artifact_path: "apps/admin/dist".to_string(),
            artifact_kind: FrontendArtifactKind::Directory,
            cargo_no_default_features: true,
            cargo_features,
            command: command_parts.join(" "),
        }
    })
}

pub fn storefront_frontend_build_plan(
    manifest: &ModulesManifest,
    cargo_profile: &str,
    cargo_target: Option<&str>,
) -> Option<FrontendBuildPlan> {
    let has_leptos_storefront = manifest.build.server.embed_storefront
        || manifest
            .build
            .storefront
            .iter()
            .any(|storefront| storefront.stack.trim().eq_ignore_ascii_case("leptos"));

    has_leptos_storefront.then(|| {
        let mut command_parts = vec![
            "cargo".to_string(),
            "build".to_string(),
            "-p".to_string(),
            "rustok-storefront".to_string(),
        ];
        if cargo_profile == "release" {
            command_parts.push("--release".to_string());
        } else {
            command_parts.push("--profile".to_string());
            command_parts.push(cargo_profile.to_string());
        }
        if let Some(target) = cargo_target {
            command_parts.push("--target".to_string());
            command_parts.push(target.to_string());
        }

        let cargo_features =
            surface_features(native_build::LeptosSurface::Storefront, "ssr", manifest);
        append_cargo_selection(&mut command_parts, true, &cargo_features);

        let mut artifact_path = String::from("target/");
        if let Some(target) = cargo_target {
            artifact_path.push_str(target);
            artifact_path.push('/');
        }
        artifact_path.push_str(binary_output_dir_name(cargo_profile));
        artifact_path.push('/');
        artifact_path.push_str(&binary_file_name("rustok-storefront", cargo_target));

        FrontendBuildPlan {
            surface: "storefront".to_string(),
            tool: FrontendBuildTool::Cargo,
            package: "rustok-storefront".to_string(),
            workspace_path: ".".to_string(),
            profile: cargo_profile.to_string(),
            target: cargo_target.map(ToString::to_string),
            artifact_path,
            artifact_kind: FrontendArtifactKind::File,
            cargo_no_default_features: true,
            cargo_features,
            command: command_parts.join(" "),
        }
    })
}

pub fn binary_output_dir_name(profile: &str) -> &str {
    if profile == "release" {
        "release"
    } else {
        profile
    }
}

pub fn binary_file_name(package: &str, cargo_target: Option<&str>) -> String {
    let exe_suffix = executable_suffix(cargo_target);
    if exe_suffix.is_empty() {
        package.to_string()
    } else {
        format!("{package}.{exe_suffix}")
    }
}

pub fn executable_suffix(cargo_target: Option<&str>) -> &'static str {
    match cargo_target {
        Some(target) if target.contains("windows") => "exe",
        Some(_) => "",
        None => std::env::consts::EXE_EXTENSION,
    }
}
