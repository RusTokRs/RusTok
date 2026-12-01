use anyhow::{Context, Result, ensure};
use std::path::Path;

use super::{
    PlannedFile,
    next_admin::{edit_host_file, match_line_endings, register_aliases},
    options::ScaffoldOptions,
    transaction::require_vacant_directory,
};

pub(super) const PACKAGES: &str = "apps/next-frontend/packages";
pub(super) const ROUTES: &str = "apps/next-frontend/src/app/[locale]/modules";
pub(super) const HOST_CONFIG: &str = "apps/next-frontend/tsconfig.json";
pub(super) const HOST_REGISTRY: &str = "apps/next-frontend/src/modules/index.ts";
pub(super) const CATALOGS: [&str; 2] = [
    "apps/next-frontend/messages/en.ftl",
    "apps/next-frontend/messages/ru.ftl",
];

pub(super) fn render(
    root: &Path,
    owner_root: &Path,
    opts: &ScaffoldOptions,
    stem: &str,
    owner_files: &[PlannedFile],
) -> Result<Vec<PlannedFile>> {
    let segment = opts.kebab_name();
    let package = format!("@rustok/{segment}-frontend");
    let register = format!("{package}/register");
    let namespace = format!("Module{stem}");
    let title = serde_json::to_string(&opts.title)?;
    let package_root = root.join(PACKAGES).join(&segment);
    let route = root.join(ROUTES).join(&segment);
    require_vacant_directory(&package_root)?;
    require_vacant_directory(&route)?;
    let render = |text: &str| {
        text.replace("__ROUTE__", &segment)
            .replace("__SLUG__", &opts.slug)
            .replace("__MODULE_STEM__", stem)
            .replace("__NAMESPACE__", &namespace)
            .replace("__TITLE__", &title)
    };
    let create = |path, text: &str| PlannedFile {
        path,
        original: None,
        content: render(text),
    };
    let mut files = [
        (
            "package.json",
            include_str!("next_storefront/package.json.in"),
        ),
        ("README.md", include_str!("next_storefront/README.md.in")),
        (
            "src/index.ts",
            "export { StorefrontRecords } from './page';\n",
        ),
        (
            "src/register.ts",
            include_str!("next_storefront/register.ts.in"),
        ),
        ("src/model.ts", include_str!("next_storefront/model.ts.in")),
        (
            "src/transport.ts",
            include_str!("next_storefront/transport.ts.in"),
        ),
        ("src/page.tsx", include_str!("next_storefront/page.tsx.in")),
    ]
    .into_iter()
    .map(|(path, template)| create(package_root.join(path), template))
    .collect::<Vec<_>>();
    files.push(create(
        route.join("layout.tsx"),
        include_str!("next_storefront/layout.tsx.in"),
    ));
    files.push(create(
        route.join("page.tsx"),
        include_str!("next_storefront/route.tsx.in"),
    ));

    let source = |relative: &str| {
        owner_files
            .iter()
            .find(|file| file.path == owner_root.join(relative))
            .map(|file| file.content.as_str())
            .with_context(|| format!("Missing generated storefront source {relative}"))
    };
    let mut operations =
        String::from("// Built from the owner's public GraphQL operation documents.\n");
    for (name, filename) in [
        ("LIST", "storefront_records"),
        ("DETAIL", "storefront_record"),
    ] {
        let doc = source(&format!("contracts/graphql/{filename}.graphql"))?;
        operations.push_str(&format!(
            "export const {name} = {};\n",
            serde_json::to_string(doc)?
        ));
    }
    files.push(create(package_root.join("src/operations.ts"), &operations));

    let keys = source("storefront/locales/en.ftl")?
        .lines()
        .filter_map(|line| {
            line.split_once(" = ")
                .map(|(key, _)| format!("  | {key:?}"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    files.push(create(package_root.join("src/messages.ts"), &format!(
        "export type MessageKey =\n{keys};\n\nexport type MessageArgs = Record<MessageKey, Record<string, never>>;\n"
    )));

    for (locale, target) in ["en", "ru"].into_iter().zip(CATALOGS) {
        let catalog = source(&format!("storefront/locales/{locale}.ftl"))?;
        files.push(edit_host_file(root, target, |original| {
            let prefix = format!("{namespace}-");
            ensure!(
                !original.lines().any(|line| line.starts_with(&prefix)),
                "Next storefront locale {locale} already declares {namespace}"
            );
            let addition = catalog
                .lines()
                .map(|line| format!("{prefix}{line}\n"))
                .collect::<String>();
            Ok(format!(
                "{original}{}",
                match_line_endings(original, &format!("\n{addition}"))
            ))
        })?);
    }
    files.push(edit_host_file(root, HOST_CONFIG, |source| {
        register_aliases(source, &segment, &package, &register)
    })?);
    files.push(edit_host_file(root, HOST_REGISTRY, |source| {
        let import = format!("import {register:?};");
        ensure!(
            !source.contains(register.as_str()),
            "Next storefront package {package} is already registered"
        );
        let anchor = match_line_endings(source, "\n\nexport * from ");
        let (before, after) = source
            .split_once(&anchor)
            .context("Next storefront module registry export block is missing")?;
        Ok(format!(
            "{before}{}{anchor}{after}",
            match_line_endings(source, &format!("\n{import}"))
        ))
    })?);
    Ok(files)
}
