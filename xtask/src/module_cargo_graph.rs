use super::*;
use std::collections::BTreeSet;
use std::time::Instant;

// The full platform hosts and Distribution composition are never owner-local
// command targets. Individual module-owned UI crates remain allowed.
const PLATFORM_PACKAGES: [&str; 4] = [
    "rustok-server",
    "rustok-admin",
    "rustok-storefront",
    "rustok-distribution",
];

struct GraphRequest {
    package: String,
    edges: &'static str,
    argv: Vec<String>,
}

/// Translate only the command shapes the current planner actually emits.
/// Refuse unknown Cargo options rather than silently measuring a different graph.
fn graph_request(command: &ModuleCommandPreview) -> Result<Option<GraphRequest>> {
    let args = command.argv.iter().map(String::as_str).collect::<Vec<_>>();
    let ["cargo", verb, tail @ ..] = args.as_slice() else {
        anyhow::bail!("Unrecognized module test command: {}", command.label);
    };
    let edges = match *verb {
        "check" => "normal,build",
        "test" => "normal,build,dev",
        "run" if command.label == "module validate" => return Ok(None),
        _ => anyhow::bail!("Unsupported Cargo graph command: {}", command.label),
    };
    let mut tail = tail.iter().copied();
    let mut package = None;
    let mut positional_filter = false;
    let mut features = None;
    let mut no_defaults = false;
    while let Some(arg) = tail.next() {
        match arg {
            "--" if *verb == "test" => break,
            "-p" if package.is_none() => {
                package = Some(
                    tail.next()
                        .filter(|name| !name.is_empty() && !name.starts_with('-'))
                        .context("Cargo graph command requires an explicit package")?,
                );
            }
            "--locked" => {}
            "--no-default-features" if !no_defaults => no_defaults = true,
            "--features" if features.is_none() => {
                features = Some(
                    tail.next()
                        .filter(|value| !value.is_empty() && !value.starts_with('-'))
                        .context("Missing test features")?,
                );
            }
            "--lib" if *verb == "test" => {}
            "--test" if *verb == "test" => {
                tail.next()
                    .filter(|name| !name.is_empty() && !name.starts_with('-'))
                    .context("Cargo graph command requires a named test target")?;
            }
            value if *verb == "test" && !value.starts_with('-') && !positional_filter => {
                positional_filter = true;
            }
            _ => anyhow::bail!("Unsupported Cargo graph option '{arg}'"),
        }
    }
    let package = package.context("Cargo graph command has no explicit package")?;
    let mut argv: Vec<String> = [
        "cargo",
        "tree",
        "--locked",
        "-p",
        package,
        "--edges",
        edges,
        "--prefix",
        "none",
        "--format",
        "{p}\t{f}",
        "--charset",
        "ascii",
        "--color",
        "never",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if no_defaults {
        argv.push("--no-default-features".into());
    }
    if let Some(value) = features {
        argv.extend(["--features".into(), value.into()]);
    }
    Ok(Some(GraphRequest {
        package: package.to_owned(),
        edges,
        argv,
    }))
}

fn parse_package_graph(output: &str) -> Result<Vec<ModuleCargoGraphPackage>> {
    let mut packages = BTreeSet::new();
    for line in output.lines() {
        if line.trim().is_empty()
            || matches!(line.trim(), "[build-dependencies]" | "[dev-dependencies]")
        {
            continue;
        }
        let line = line.strip_suffix(" (*)").unwrap_or(line);
        let (display, features) = line.split_once('\t').context("Malformed Cargo graph row")?;
        let mut identity = display.split_whitespace();
        let name = identity
            .next()
            .context("Cargo graph row has no package name")?;
        let version = identity
            .next()
            .context("Cargo graph row has no package version")?;
        anyhow::ensure!(
            version
                .strip_prefix('v')
                .is_some_and(|value| Version::parse(value).is_ok()),
            "Malformed Cargo graph version for '{name}'"
        );
        let enabled_features = features
            .split(',')
            .map(str::trim)
            .filter(|feature| !feature.is_empty())
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        packages.insert(ModuleCargoGraphPackage {
            package: name.to_owned(),
            package_id_display: display.to_owned(),
            enabled_features,
        });
    }
    anyhow::ensure!(!packages.is_empty(), "Cargo graph has no package rows");
    Ok(packages.into_iter().collect())
}

fn validate_graph_root_and_isolation(
    root: &str,
    packages: &[ModuleCargoGraphPackage],
) -> Result<()> {
    anyhow::ensure!(
        packages.iter().any(|package| package.package == root),
        "Cargo graph did not include requested package '{root}'"
    );
    for package in packages {
        anyhow::ensure!(
            !PLATFORM_PACKAGES.contains(&package.package.as_str()),
            "Narrow Cargo graph for '{root}' selected platform composition package '{}'",
            package.package
        );
    }
    Ok(())
}

pub(crate) fn resolve_module_test_graphs(
    plan: &mut ModuleTestPlanPreview,
    manifest: &Manifest,
) -> Result<()> {
    let scope = plan
        .scope
        .as_mut()
        .context("Module test scope is missing")?;
    let declared_owners = scope
        .selected_owners
        .iter()
        .map(|owner| owner.slug.as_str())
        .collect::<BTreeSet<_>>();
    let mut graphs = Vec::new();
    for (index, command) in plan.commands.iter().enumerate() {
        let Some(request) = graph_request(command)? else {
            continue;
        };
        anyhow::ensure!(
            scope
                .cargo_targets
                .iter()
                .any(|target| target.package == request.package),
            "Cargo graph target '{}' is not in the reviewed command scope",
            request.package
        );
        let start = Instant::now();
        let output = Command::new(&request.argv[0])
            .args(&request.argv[1..])
            .current_dir(workspace_root())
            .output()
            .with_context(|| format!("Cannot resolve Cargo tree for '{}'", request.package))?;
        let elapsed_ms = start.elapsed().as_millis();
        anyhow::ensure!(
            output.status.success(),
            "Cargo tree for '{}' failed: {}",
            request.package,
            String::from_utf8_lossy(&output.stderr)
        );
        let packages = parse_package_graph(&String::from_utf8(output.stdout)?)?;
        validate_graph_root_and_isolation(&request.package, &packages)?;
        let names = packages
            .iter()
            .map(|package| package.package.as_str())
            .collect::<BTreeSet<_>>();
        let instances = packages
            .iter()
            .map(|package| package.package_id_display.as_str())
            .collect::<BTreeSet<_>>();
        let mut additional_project_owners = manifest
            .modules
            .iter()
            .filter(|(slug, spec)| {
                !declared_owners.contains(slug.as_str()) && names.contains(spec.crate_name.as_str())
            })
            .map(|(slug, _)| slug.clone())
            .collect::<Vec<_>>();
        additional_project_owners.sort();
        graphs.push(ModuleCargoGraphPreview {
            command_index: index,
            package: request.package,
            dependency_edges: request.edges,
            resolution_command: request.argv,
            unique_package_instances: instances.len(),
            feature_variants: packages.len(),
            elapsed_ms,
            additional_project_owners,
            packages,
        });
    }
    anyhow::ensure!(!graphs.is_empty(), "No owner-target Cargo graph requested");
    scope
        .unresolved
        .retain(|item| *item != "resolved_transitive_cargo_packages_and_features");
    scope
        .unresolved
        .push("actual_compiled_and_linked_package_units");
    plan.cargo_graphs = Some(graphs);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(argv: &[&str]) -> ModuleCommandPreview {
        ModuleCommandPreview {
            label: "test".into(),
            argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
        }
    }

    #[test]
    fn cargo_graph_request_preserves_edges_and_refuses_unreviewed_features() {
        let check = graph_request(&command(&["cargo", "check", "-p", "rustok-blog"]))
            .unwrap()
            .unwrap();
        assert_eq!(check.edges, "normal,build");
        let test = graph_request(&command(&[
            "cargo",
            "test",
            "--locked",
            "-p",
            "rustok-blog",
            "--test",
            "fixture",
            "one_case",
            "--",
            "--ignored",
            "--exact",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(test.edges, "normal,build,dev");
        assert_eq!(test.package, "rustok-blog");
        assert!(test.argv.iter().any(|arg| arg == "--locked"));
        assert!(graph_request(&command(&["cargo", "test", "--workspace"])).is_err());
        assert!(
            graph_request(&command(&[
                "cargo",
                "check",
                "-p",
                "rustok-blog",
                "--all-features"
            ]))
            .is_err()
        );
    }

    #[test]
    fn cargo_graph_parser_preserves_feature_variants_and_refuses_platform_host() {
        let graph = concat!(
            "rustok-blog v0.1.0 (/owner)\tdefault,server\n",
            "[build-dependencies]\nshared v1.2.3\ta\nshared v1.2.3\ta (*)\n",
            "[dev-dependencies]\nshared v1.2.3\tb\n",
        );
        let packages = parse_package_graph(graph).unwrap();
        assert_eq!(packages.len(), 3);
        validate_graph_root_and_isolation("rustok-blog", &packages).unwrap();
        assert!(validate_graph_root_and_isolation("unselected", &packages).is_err());
        let host =
            parse_package_graph("rustok-blog v0.1.0\tserver\nrustok-server v0.1.0\tdefault\n")
                .unwrap();
        assert!(validate_graph_root_and_isolation("rustok-blog", &host).is_err());
        assert!(parse_package_graph("not a valid row").is_err());
    }
}
