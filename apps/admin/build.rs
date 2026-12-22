use serde::Deserialize;
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
struct ModulesManifest {
    #[serde(default)]
    modules: BTreeMap<String, ModuleSpec>,
}

#[derive(Debug, Deserialize)]
struct ModuleSpec {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    required: bool,
}

#[derive(Debug, Deserialize)]
struct ModulePackageManifest {
    module: ModuleMetadata,
    #[serde(default)]
    provides: ModuleProvides,
    #[serde(default)]
    settings: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Deserialize)]
struct ModuleMetadata {
    slug: String,
    name: String,
    #[serde(default)]
    ui_classification: String,
}

#[derive(Debug, Default, Deserialize)]
struct ModuleProvides {
    #[serde(default)]
    admin_ui: Option<LeptosUiContract>,
    #[serde(default)]
    admin_support: Option<LeptosUiSupportContract>,
}

#[derive(Debug, Default, Deserialize)]
struct LeptosUiSupportContract {
    #[serde(default)]
    leptos_crate: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct LeptosUiContract {
    #[serde(default)]
    leptos_crate: Option<String>,
    #[serde(default)]
    route_segment: Option<String>,
    #[serde(default)]
    nav_label: Option<String>,
    #[serde(default)]
    nav_label_key: Option<String>,
    #[serde(default)]
    nav_group: Option<String>,
    #[serde(default)]
    nav_order: Option<usize>,
    #[serde(default)]
    nav_permissions_any: Option<Vec<String>>,
    #[serde(default)]
    shell_links: Vec<ShellLinkContract>,
    #[serde(default)]
    child_pages: Vec<AdminNestedPageContract>,
    #[serde(default)]
    protected_document_subpath: Option<String>,
    #[serde(default)]
    components: Vec<AdminUiComponentContract>,
}

#[derive(Debug, Deserialize)]
struct ShellLinkContract {
    section: ShellLinkSection,
    href: String,
    icon: String,
    label: String,
    label_key: String,
    detail_label_key: Option<String>,
    nav_permissions_any: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ShellLinkSection {
    Management,
    Account,
}

#[derive(Debug, Default, Deserialize)]
struct AdminUiComponentContract {
    #[serde(default)]
    id: String,
    #[serde(default)]
    component: String,
    #[serde(default)]
    slot: String,
    #[serde(default)]
    order: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
struct AdminNestedPageContract {
    subpath: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    nav_label: Option<String>,
    #[serde(default)]
    nav_label_key: Option<String>,
}

#[derive(Debug)]
struct AdminUiEntry {
    slug: String,
    crate_ident: String,
    component_name: String,
    route_segment: String,
    nav_label: String,
    nav_label_key: Option<String>,
    nav_group: String,
    nav_order: usize,
    nav_permissions_any: Option<Vec<String>>,
    has_settings: bool,
    child_pages: Vec<AdminChildPageEntry>,
    protected_document_subpath: Option<String>,
    shell_links: Vec<ShellLinkContract>,
    components: Vec<AdminUiComponentEntry>,
}

#[derive(Debug)]
struct AdminUiComponentEntry {
    id: String,
    component_name: String,
    slot: AdminSlot,
    order: usize,
}

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdminSlot {
    DashboardMetric,
    DashboardSection,
    NavItem,
    HeaderActions,
    SidebarFooter,
}

fn valid_route_segment(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn admin_slot_from_manifest(raw: Option<&str>) -> Result<AdminSlot, Box<dyn Error>> {
    match raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("dashboard_section")
    {
        "dashboard_metric" | "dashboard:metric" => Ok(AdminSlot::DashboardMetric),
        "dashboard_section" | "dashboard:section" => Ok(AdminSlot::DashboardSection),
        "nav_item" | "nav:item" => Ok(AdminSlot::NavItem),
        "header_actions" | "header:actions" => Ok(AdminSlot::HeaderActions),
        "sidebar_footer" | "sidebar:footer" => Ok(AdminSlot::SidebarFooter),
        other => Err(format!("unsupported admin slot `{other}`").into()),
    }
}

fn admin_slot_expr(slot: AdminSlot) -> &'static str {
    match slot {
        AdminSlot::DashboardMetric => "AdminSlot::DashboardMetric",
        AdminSlot::DashboardSection => "AdminSlot::DashboardSection",
        AdminSlot::NavItem => "AdminSlot::NavItem",
        AdminSlot::HeaderActions => "AdminSlot::HeaderActions",
        AdminSlot::SidebarFooter => "AdminSlot::SidebarFooter",
    }
}

#[derive(Debug)]
struct CoreModuleEntry {
    slug: String,
}

#[derive(Debug)]
struct AdminChildPageEntry {
    subpath: String,
    title: String,
    nav_label: String,
    nav_label_key: Option<String>,
}

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=Cargo.toml");

    generate_admin_module_codegen()?;

    Ok(())
}

fn generate_admin_module_codegen() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-env-changed=RUSTOK_MODULES_MANIFEST");
    let root = workspace_root();
    let manifest_path = match std::env::var_os("RUSTOK_MODULES_MANIFEST") {
        Some(path) => root.join(path),
        None => root.join("modules.toml"),
    };
    println!("cargo::rerun-if-changed={}", manifest_path.display());

    let modules: ModulesManifest = toml::from_str(&fs::read_to_string(&manifest_path)?)?;
    let host_cargo: toml::Value =
        toml::from_str(&fs::read_to_string(root.join("apps/admin/Cargo.toml"))?)?;
    let mut entries = Vec::new();
    let mut core_modules = Vec::new();

    for (manifest_slug, spec) in modules.modules {
        let required = spec.required;
        let Some(module_root) = spec.path.map(|value| workspace_root().join(value)) else {
            continue;
        };
        let package_manifest_path = module_root.join("rustok-module.toml");
        println!(
            "cargo::rerun-if-changed={}",
            package_manifest_path.display()
        );
        if !package_manifest_path.is_file() {
            return Err(format!(
                "module '{manifest_slug}' is missing {}",
                package_manifest_path.display()
            )
            .into());
        }
        let package_manifest: ModulePackageManifest =
            toml::from_str(&fs::read_to_string(&package_manifest_path)?)?;
        if package_manifest.module.slug != manifest_slug {
            return Err(format!(
                "module '{manifest_slug}' has mismatched package slug '{}'",
                package_manifest.module.slug
            )
            .into());
        }
        validate_admin_ui_wiring(&module_root, &package_manifest)?;
        if required {
            core_modules.push(CoreModuleEntry {
                slug: manifest_slug.clone(),
            });
        }
        let Some(admin_ui) = package_manifest.provides.admin_ui else {
            continue;
        };
        let leptos_crate = admin_ui
            .leptos_crate
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| format!("module '{manifest_slug}' admin surface has no Leptos crate"))?;

        let slug = package_manifest.module.slug;
        let feature = format!("ui-{}", slug.replace('_', "-"));
        let declared_feature = host_cargo
            .get("features")
            .and_then(|features| features.get(&feature));
        let cargo_feature_env = format!(
            "CARGO_FEATURE_{}",
            feature.replace('-', "_").to_ascii_uppercase()
        );
        if declared_feature.is_some() && std::env::var_os(cargo_feature_env).is_none() {
            continue;
        }
        if host_cargo
            .get("dependencies")
            .and_then(|deps| deps.get(leptos_crate.as_str()))
            .is_none()
        {
            return Err(format!("module '{slug}' admin UI dependency '{leptos_crate}' is missing from host Cargo.toml").into());
        }
        let name = package_manifest.module.name;
        let nav_group = admin_ui
            .nav_group
            .as_deref()
            .map(normalize_nav_group)
            .unwrap_or_else(|| default_nav_group(&slug).to_string());
        let nav_order = admin_ui
            .nav_order
            .unwrap_or_else(|| default_nav_order(&slug));
        let has_settings = !package_manifest.settings.is_empty();
        if let Some(path) = admin_ui.protected_document_subpath.as_deref() {
            if path.is_empty()
                || !path.split('/').all(valid_route_segment)
                || !admin_ui.child_pages.iter().any(|page| page.subpath == path)
            {
                return Err(format!("module '{slug}' protected document subpath '{path}' is not an exact declared Admin child page").into());
            }
        }
        entries.push(AdminUiEntry {
            component_name: format!("{}Admin", pascal_case(&slug)),
            route_segment: admin_ui.route_segment.unwrap_or_else(|| slug.clone()),
            nav_label: admin_ui.nav_label.unwrap_or_else(|| name.clone()),
            nav_label_key: admin_ui.nav_label_key,
            nav_group,
            nav_order,
            nav_permissions_any: admin_ui.nav_permissions_any,
            shell_links: admin_ui.shell_links,
            has_settings,
            protected_document_subpath: admin_ui.protected_document_subpath,
            child_pages: admin_ui
                .child_pages
                .into_iter()
                .map(|page| {
                    let subpath = page.subpath.trim_matches('/').to_string();
                    if subpath.is_empty() || !subpath.split('/').all(valid_route_segment) {
                        return Err(format!(
                            "module '{slug}' has invalid admin child path '{}'",
                            page.subpath
                        )
                        .into());
                    }
                    let fallback = title_case(subpath.rsplit('/').next().unwrap_or("page"));
                    Ok(AdminChildPageEntry {
                        title: page.title.unwrap_or_else(|| fallback.clone()),
                        nav_label: page.nav_label.unwrap_or_else(|| fallback.clone()),
                        nav_label_key: page.nav_label_key,
                        subpath,
                    })
                })
                .collect::<Result<Vec<_>, Box<dyn Error>>>()?,
            components: admin_ui
                .components
                .into_iter()
                .enumerate()
                .map(|(idx, comp)| {
                    if comp.slot.trim().is_empty() {
                        return Err(
                            format!("module '{slug}' has an empty admin component slot").into()
                        );
                    }
                    let slot = admin_slot_from_manifest(Some(&comp.slot))?;
                    let component_name = if comp.component.trim().is_empty() {
                        format!("{}Admin", pascal_case(&slug))
                    } else {
                        comp.component.trim().to_string()
                    };
                    let id = if comp.id.trim().is_empty() {
                        format!("{}-component-{}", slug, idx)
                    } else {
                        comp.id.trim().to_string()
                    };
                    Ok(AdminUiComponentEntry {
                        id,
                        component_name,
                        slot,
                        order: comp.order.unwrap_or(50 + idx * 10),
                    })
                })
                .collect::<Result<Vec<_>, Box<dyn Error>>>()?,
            slug,
            crate_ident: leptos_crate.replace('-', "_"),
        });
    }

    let mut routes = std::collections::HashSet::new();
    let mut ids = std::collections::HashSet::new();
    for entry in &entries {
        if !valid_route_segment(&entry.route_segment)
            || !routes.insert(entry.route_segment.as_str())
        {
            return Err(format!(
                "invalid or duplicate admin route '{}' from module '{}'",
                entry.route_segment, entry.slug
            )
            .into());
        }
        let mut children = std::collections::HashSet::new();
        for page in &entry.child_pages {
            if !children.insert(page.subpath.as_str()) {
                return Err(format!(
                    "duplicate admin child path '{}' from module '{}'",
                    page.subpath, entry.slug
                )
                .into());
            }
        }
        for component in &entry.components {
            if !ids.insert(component.id.as_str()) {
                return Err(format!(
                    "duplicate admin component id '{}' from module '{}'",
                    component.id, entry.slug
                )
                .into());
            }
        }
    }

    let mut claimed =
        std::collections::HashSet::from(["/dashboard", "/modules", "/install", "/mcp"]);
    for entry in &entries {
        for link in &entry.shell_links {
            let valid_path = link.href.strip_prefix('/').is_some_and(|path| {
                path.split('/').all(|segment| {
                    !segment.is_empty()
                        && segment
                            .bytes()
                            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
                })
            });
            if !valid_path || !claimed.insert(link.href.as_str()) {
                return Err(format!(
                    "invalid or duplicate admin shell link `{}` from module `{}`",
                    link.href, entry.slug
                )
                .into());
            }
        }
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    fs::write(
        out_dir.join("module_registry_codegen.rs"),
        render_admin_registry_codegen(&entries, &core_modules),
    )?;

    Ok(())
}

fn validate_admin_ui_wiring(
    module_root: &Path,
    package_manifest: &ModulePackageManifest,
) -> Result<(), Box<dyn Error>> {
    let ui_manifest_path = module_root.join("admin").join("Cargo.toml");
    if ui_manifest_path.is_file() {
        println!("cargo::rerun-if-changed={}", ui_manifest_path.display());
    }
    if package_manifest.provides.admin_ui.is_some()
        && package_manifest.provides.admin_support.is_some()
    {
        return Err(format!(
            "module '{}' declares both admin surface and support",
            package_manifest.module.slug
        )
        .into());
    }
    // The admin/ sub-crate is declared either as a UI surface
    // ([provides.admin_ui]) or as a support crate
    // ([provides.admin_support]) whose components are composed into other
    // surfaces; support crates are not registered by codegen.
    let declared_crate = package_manifest
        .provides
        .admin_ui
        .as_ref()
        .and_then(|ui| ui.leptos_crate.as_deref())
        .or_else(|| {
            package_manifest
                .provides
                .admin_support
                .as_ref()
                .and_then(|ui| ui.leptos_crate.as_deref())
        })
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if ui_manifest_path.exists()
        && declared_crate.is_none()
        && !(package_manifest.module.ui_classification == "future_ui"
            && package_manifest.provides.admin_ui.is_none()
            && package_manifest.provides.admin_support.is_none())
    {
        return Err(format!(
            "module '{}' contains {}, but rustok-module.toml is missing [provides.admin_ui].leptos_crate or [provides.admin_support].leptos_crate",
            package_manifest.module.slug,
            ui_manifest_path.display()
        )
        .into());
    }

    if !ui_manifest_path.exists() && declared_crate.is_some() {
        return Err(format!(
            "module '{}' declares [provides.admin_ui].leptos_crate or [provides.admin_support].leptos_crate, but {} is missing",
            package_manifest.module.slug,
            ui_manifest_path.display()
        )
        .into());
    }

    Ok(())
}

fn render_admin_registry_codegen(
    entries: &[AdminUiEntry],
    core_modules: &[CoreModuleEntry],
) -> String {
    let mut out = String::new();
    out.push_str("#[allow(unused_imports)]\n");
    out.push_str("use leptos::prelude::*;\n");
    out.push_str("#[allow(unused_imports)]\n");
    out.push_str(
        "use crate::app::modules::{register_component, register_page, AdminChildPageRegistration, AdminComponentRegistration, AdminPageRegistration, AdminSlot};\n\n",
    );
    out.push_str("pub fn core_module_slugs() -> &'static [&'static str] {\n");
    out.push_str("    &[\n");
    for module in core_modules {
        out.push_str(&format!("        \"{}\",\n", module.slug));
    }
    out.push_str("    ]\n}\n\n");

    for entry in entries {
        if entry.child_pages.is_empty() {
            continue;
        }
        out.push_str(&format!(
            "const {const_name}: &[AdminChildPageRegistration] = &[\n",
            const_name = admin_child_pages_const_name(&entry.slug),
        ));
        for page in &entry.child_pages {
            out.push_str(&format!(
                "    AdminChildPageRegistration {{ subpath: {subpath:?}, title: {title:?}, nav_label: {nav_label:?} }},\n",
                subpath = page.subpath,
                title = page.title,
                nav_label = page.nav_label,
            ));
        }
        out.push_str("];\n\n");
    }

    out.push_str("pub fn module_navigation_entries() -> &'static [super::GeneratedModuleNavigationEntry] {\n");
    out.push_str("    &[\n");
    for entry in entries {
        out.push_str(&format!(
            "        super::GeneratedModuleNavigationEntry {{ module_slug: {slug:?}, route_segment: {route_segment:?}, nav_label: {nav_label:?}, nav_group: {nav_group:?}, nav_order: {nav_order}, nav_permissions_any: {nav_permissions_any}, has_settings: {has_settings}, child_pages: {child_pages} }},\n",
            slug = entry.slug,
            route_segment = entry.route_segment,
            nav_label = entry.nav_label,
            nav_group = entry.nav_group,
            nav_order = entry.nav_order,
            nav_permissions_any = entry.nav_permissions_any.as_ref().map_or_else(
                || "None".to_string(),
                |keys| format!("Some(&{keys:?})"),
            ),
            has_settings = entry.has_settings,
            child_pages = if entry.child_pages.is_empty() {
                "&[]".to_string()
            } else {
                admin_child_pages_const_name(&entry.slug)
            },
        ));
    }
    out.push_str("    ]\n");
    out.push_str("}\n\n");

    out.push_str("pub fn module_shell_links() -> &'static [super::ModuleShellLink] { &[\n");
    for entry in entries {
        for link in &entry.shell_links {
            out.push_str(&format!(
                "    super::ModuleShellLink {{ module_slug: {slug:?}, section: super::ShellLinkSection::{section:?}, href: {href:?}, icon: {icon:?}, label: {label:?}, label_key: {label_key:?}, detail_label_key: {detail}, nav_permissions_any: {nav_permissions_any}, translate: {module}::translate_ui }},\n",
                slug = entry.slug,
                section = link.section,
                href = link.href,
                icon = link.icon,
                label = link.label,
                label_key = link.label_key,
                detail = link.detail_label_key.as_ref().map_or_else(
                    || "None".to_string(), |key| format!("Some({key:?})"),
                ),
                nav_permissions_any = link.nav_permissions_any.as_ref().map_or_else(
                    || "None".to_string(),
                    |keys| format!("Some(&{keys:?})"),
                ),
                module = entry.crate_ident,
            ));
        }
    }
    out.push_str("] }\n\n");

    let mut labels = String::new();
    for entry in entries {
        let pages = std::iter::once(("", &entry.nav_label_key)).chain(
            entry
                .child_pages
                .iter()
                .map(|page| (page.subpath.as_str(), &page.nav_label_key)),
        );
        for (path, key) in pages {
            if let Some(key) = key {
                labels.push_str(&format!(
                    "        ({:?}, {path:?}) => {}::translate_ui(Some(locale), {key:?}, fallback),\n",
                    entry.slug, entry.crate_ident,
                ));
            }
        }
    }
    if labels.is_empty() {
        out.push_str("pub fn module_navigation_label(_: &str, _: &str, _: &str, fallback: &str) -> String { fallback.to_owned() }\n\n");
    } else {
        out.push_str("pub fn module_navigation_label(slug: &str, subpath: &str, locale: &str, fallback: &str) -> String {\n    match (slug, subpath) {\n");
        out.push_str(&labels);
        out.push_str("        _ => fallback.to_owned(),\n    }\n}\n\n");
    }

    out.push_str("pub fn register_generated_components() {\n");
    if entries.is_empty() {
        out.push_str("}\n\n");
    } else {
        for entry in entries {
            out.push_str(&format!(
                "    register_page(AdminPageRegistration {{ module_slug: {slug:?}, route_segment: {route_segment:?}, title: {title:?}, child_pages: {child_pages}, document: {document}, render: {page_fn} }});\n",
                slug = entry.slug,
                route_segment = entry.route_segment,
                title = entry.nav_label,
                child_pages = if entry.child_pages.is_empty() {
                    "&[]".to_string()
                } else {
                    admin_child_pages_const_name(&entry.slug)
                },
                document = entry.protected_document_subpath.as_ref().map_or_else(
                    || "None".to_owned(),
                    |subpath| format!("Some(crate::app::modules::AdminDocumentRegistration {{ subpath: {subpath:?}, read: {}::read_admin_document }})", entry.crate_ident),
                ),
                page_fn = admin_page_render_fn_name(&entry.slug),
            ));
            for component in &entry.components {
                out.push_str(&format!(
                    "    register_component(AdminComponentRegistration {{ id: {id:?}, module_slug: Some({slug:?}), slot: {slot_expr}, order: {order}, render: {fn_name} }});\n",
                    id = component.id,
                    slug = entry.slug,
                    slot_expr = admin_slot_expr(component.slot),
                    order = component.order,
                    fn_name = admin_component_render_fn_name(&entry.slug, &component.id),
                ));
            }
        }
        out.push_str("}\n\n");
    }

    for entry in entries {
        let page_component_path = if entry.slug == "search" {
            "crate::app::modules::SearchAdminComposition".to_string()
        } else {
            format!("{}::{}", entry.crate_ident, entry.component_name)
        };
        out.push_str(&format!(
            "fn {fn_name}() -> AnyView {{\n",
            fn_name = admin_page_render_fn_name(&entry.slug)
        ));
        out.push_str("    view! {\n");
        out.push_str(&format!(
            "        <{page_component_path} />\n",
            page_component_path = page_component_path,
        ));
        out.push_str("    }\n");
        out.push_str("    .into_any()\n");
        out.push_str("}\n\n");

        for component in &entry.components {
            let fn_name = admin_component_render_fn_name(&entry.slug, &component.id);
            let component_path = format!("{}::{}", entry.crate_ident, component.component_name);
            out.push_str(&format!("fn {fn_name}() -> AnyView {{\n"));
            out.push_str("    view! {\n");
            out.push_str(&format!("        <{component_path} />\n"));
            out.push_str("    }\n");
            out.push_str("    .into_any()\n");
            out.push_str("}\n\n");
        }
    }

    out
}

fn normalize_nav_group(group: &str) -> String {
    match group.trim().to_ascii_lowercase().as_str() {
        "content" => "Content",
        "commerce" => "Commerce",
        "runtime" => "Runtime",
        "governance" => "Governance",
        "automation" => "Automation",
        "other" => "Other",
        _ => "Other",
    }
    .to_string()
}

fn default_nav_group(slug: &str) -> &'static str {
    match slug {
        "pages" | "blog" | "forum" | "comments" | "media" | "seo" => "Content",
        "product" | "pricing" | "inventory" | "order" | "customer" | "commerce" | "fulfillment"
        | "region" => "Commerce",
        "search" | "channel" | "index" | "outbox" => "Runtime",
        "tenant" | "rbac" => "Governance",
        "workflow" => "Automation",
        _ => "Other",
    }
}

fn default_nav_order(slug: &str) -> usize {
    match slug {
        "pages" => 10,
        "blog" => 20,
        "forum" => 30,
        "comments" => 40,
        "media" => 50,
        "seo" => 60,
        "product" => 10,
        "pricing" => 20,
        "inventory" => 30,
        "order" => 40,
        "customer" => 50,
        "commerce" => 60,
        "fulfillment" => 70,
        "region" => 80,
        "search" => 10,
        "channel" => 20,
        "index" => 30,
        "outbox" => 40,
        "tenant" => 10,
        "rbac" => 20,
        "workflow" => 10,
        _ => 500,
    }
}

fn admin_component_render_fn_name(slug: &str, component_id: &str) -> String {
    format!(
        "render_{}_{}_component",
        slug.replace('-', "_"),
        component_id.replace(['-', ':', '.'], "_")
    )
}

fn admin_page_render_fn_name(slug: &str) -> String {
    format!("render_{}_admin_page", slug.replace('-', "_"))
}

fn admin_child_pages_const_name(slug: &str) -> String {
    format!(
        "{}_ADMIN_CHILD_PAGES",
        slug.replace('-', "_").to_ascii_uppercase()
    )
}

fn pascal_case(value: &str) -> String {
    value
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect()
}

fn title_case(value: &str) -> String {
    value
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn workspace_root() -> PathBuf {
    PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(PathBuf::from)
        .expect("workspace root should be resolvable from apps/admin")
}
