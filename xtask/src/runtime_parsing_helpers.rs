use super::*;

pub(crate) struct RuntimeModuleSource {
    pub(crate) path: PathBuf,
    pub(crate) content: String,
}

pub(crate) fn load_runtime_module_source(
    module_root: &Path,
) -> Result<Option<RuntimeModuleSource>> {
    let src_root = module_root.join("src");
    let mut matches = Vec::new();

    for file_name in ["module.rs", "lib.rs"] {
        let path = src_root.join(file_name);
        if !path.exists() {
            continue;
        }
        let content = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        if extract_runtime_module_entry_type(&content).is_some() {
            matches.push(RuntimeModuleSource { path, content });
        }
    }

    match matches.len() {
        0 => Ok(None),
        1 => Ok(matches.pop()),
        _ => anyhow::bail!(
            "Module runtime contract is ambiguous: both {} and {} implement RusToKModule",
            src_root.join("module.rs").display(),
            src_root.join("lib.rs").display()
        ),
    }
}

pub(crate) fn extract_runtime_module_dependencies(
    module_root: &Path,
) -> Result<Option<HashSet<String>>> {
    let Some(source) = load_runtime_module_source(module_root)? else {
        return Ok(None);
    };
    let content = source.content;

    let marker = "fn dependencies(&self)";
    let Some(marker_index) = content.find(marker) else {
        return Ok(Some(HashSet::new()));
    };

    let tail = &content[marker_index..];
    let Some(body_start_offset) = tail.find('{') else {
        return Ok(Some(HashSet::new()));
    };
    let body = &tail[body_start_offset..];
    let Some(array_start_offset) = body.find("&[") else {
        return Ok(Some(HashSet::new()));
    };
    let array_tail = &body[(array_start_offset + 2)..];
    let Some(array_end_offset) = array_tail.find(']') else {
        anyhow::bail!(
            "Failed to parse RusToKModule::dependencies() in {}",
            source.path.display()
        );
    };
    let array_body = &array_tail[..array_end_offset];

    Ok(Some(
        extract_string_literals(array_body)
            .into_iter()
            .collect::<HashSet<_>>(),
    ))
}

pub(crate) fn infer_runtime_module_entry_type(module_root: &Path) -> Result<Option<String>> {
    Ok(load_runtime_module_source(module_root)?
        .and_then(|source| extract_runtime_module_entry_type(&source.content)))
}

pub(crate) fn extract_runtime_module_entry_type(content: &str) -> Option<String> {
    let marker = "impl RusToKModule for ";
    let start = content.find(marker)? + marker.len();
    let ident = content[start..]
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
        .collect::<String>();
    if ident.is_empty() {
        return None;
    }

    Some(ident)
}

pub(crate) fn extract_runtime_module_kind(content: &str) -> Option<&'static str> {
    let body = extract_runtime_method_body(content, "kind")?;
    if body.contains("ModuleKind::Core") {
        return Some("Core");
    }
    if body.contains("ModuleKind::Optional") {
        return Some("Optional");
    }
    None
}

pub(crate) fn extract_runtime_method_body<'a>(
    content: &'a str,
    method_name: &str,
) -> Option<&'a str> {
    let marker = format!("fn {method_name}(&self)");
    let marker_index = content.find(&marker)?;
    let tail = &content[marker_index..];
    let body_start_offset = tail.find('{')?;
    let body = &tail[(body_start_offset + 1)..];
    let mut depth = 1usize;

    for (index, ch) in body.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&body[..index]);
                }
            }
            _ => {}
        }
    }

    None
}

pub(crate) fn extract_string_literals(input: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut current = String::new();
    let mut in_string = false;
    let mut escape = false;

    for ch in input.chars() {
        if !in_string {
            if ch == '"' {
                in_string = true;
                current.clear();
            }
            continue;
        }

        if escape {
            current.push(ch);
            escape = false;
            continue;
        }

        match ch {
            '\\' => escape = true,
            '"' => {
                values.push(current.clone());
                current.clear();
                in_string = false;
            }
            _ => current.push(ch),
        }
    }

    values
}

/// Read the trait method's actual return expression, not the next quoted
/// string in the source file. Unsupported expressions must remain unresolved.
pub(crate) fn extract_runtime_string_method(
    source: &RuntimeModuleSource,
    method_name: &str,
) -> Result<String> {
    let file = syn::parse_file(&source.content).context("Invalid runtime Rust source")?;
    let mut methods = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(item)
                if item
                    .trait_
                    .as_ref()
                    .and_then(|(path, _)| path.segments.last())
                    .is_some_and(|segment| segment.ident == "RusToKModule") =>
            {
                Some(item.items.iter())
            }
            _ => None,
        })
        .flatten()
        .filter_map(|item| match item {
            syn::ImplItem::Fn(method) if method.sig.ident == method_name => Some(method),
            _ => None,
        });
    let method = methods
        .next()
        .context("Runtime metadata method is absent")?;
    anyhow::ensure!(
        methods.next().is_none(),
        "Runtime metadata method is ambiguous"
    );
    let [syn::Stmt::Expr(expression, None)] = method.block.stmts.as_slice() else {
        anyhow::bail!(
            "Runtime metadata must return a single literal or crate-local string constant"
        );
    };

    if let Some(value) = literal_string(expression) {
        return Ok(value);
    }
    if let syn::Expr::Path(expression) = expression
        && expression.qself.is_none()
    {
        return resolve_crate_string_constant(source, &expression.path);
    }
    anyhow::bail!("Unresolved runtime metadata expression")
}

fn literal_string(expression: &syn::Expr) -> Option<String> {
    if let syn::Expr::Lit(expression) = expression
        && let syn::Lit::Str(value) = &expression.lit
    {
        return Some(value.value());
    }
    None
}

fn resolve_crate_string_constant(source: &RuntimeModuleSource, path: &syn::Path) -> Result<String> {
    // The owner manifests currently use direct crate::migrations::MODULE_SLUG
    // paths. Resolve direct crate-root and child-module constants only; do not
    // guess reexports, aliases or arbitrary Rust evaluation.
    let segments: Vec<_> = path.segments.iter().collect();
    anyhow::ensure!(
        path.leading_colon.is_none()
            && segments
                .iter()
                .all(|segment| matches!(&segment.arguments, syn::PathArguments::None)),
        "Unresolved runtime metadata constant path"
    );
    let src = source
        .path
        .parent()
        .context("Missing runtime source directory")?;
    let root_path = src.join("lib.rs");
    let root = syn::parse_file(&fs::read_to_string(&root_path)?)
        .with_context(|| format!("Invalid crate root {}", root_path.display()))?;
    match segments.as_slice() {
        [prefix, name] if prefix.ident == "crate" => string_constant(&root.items, &name.ident),
        [prefix, module, name] if prefix.ident == "crate" => {
            let mut declarations = root.items.iter().filter_map(|item| match item {
                syn::Item::Mod(item) if item.ident == module.ident => Some(item),
                _ => None,
            });
            let declaration = declarations
                .next()
                .context("Constant module is not declared")?;
            anyhow::ensure!(
                declarations.next().is_none()
                    && !declaration.attrs.iter().any(|attr| {
                        attr.path().is_ident("path") || attr.path().is_ident("cfg_attr")
                    }),
                "Constant module source is ambiguous or redirected"
            );
            if let Some((_, items)) = &declaration.content {
                return string_constant(items, &name.ident);
            }

            let module_name = module.ident.to_string();
            let flat = src.join(format!("{module_name}.rs"));
            let nested = src.join(module_name).join("mod.rs");
            let module_path = match (flat.try_exists()?, nested.try_exists()?) {
                (true, false) => flat,
                (false, true) => nested,
                _ => anyhow::bail!("Constant module source is absent or ambiguous"),
            };
            let parsed = syn::parse_file(&fs::read_to_string(&module_path)?)
                .with_context(|| format!("Invalid constant module {}", module_path.display()))?;
            string_constant(&parsed.items, &name.ident)
        }
        _ => anyhow::bail!("Unresolved runtime metadata constant path"),
    }
}

fn string_constant(items: &[syn::Item], name: &syn::Ident) -> Result<String> {
    let mut constants = items.iter().filter_map(|item| match item {
        syn::Item::Const(item) if item.ident == *name => Some(item),
        _ => None,
    });
    let constant = constants
        .next()
        .context("Runtime metadata constant is absent")?;
    anyhow::ensure!(
        constants.next().is_none(),
        "Runtime metadata constant is ambiguous"
    );
    literal_string(&constant.expr).context("Runtime metadata constant is not a string literal")
}

#[cfg(test)]
mod runtime_string_tests {
    use super::*;

    fn source(content: String) -> RuntimeModuleSource {
        RuntimeModuleSource {
            path: PathBuf::from("src/module.rs"),
            content,
        }
    }

    #[test]
    fn parses_escaped_rust_metadata_strings() {
        let original = "An \"Example\" with backslash \\ and new\nline";
        let source = source(format!(
            "impl RusToKModule for Demo {{ fn name(&self) -> &'static str {{ {:?} }} }}",
            original
        ));
        assert_eq!(
            extract_runtime_string_method(&source, "name").unwrap(),
            original
        );
    }

    #[test]
    fn rejects_invalid_rust_metadata_escapes() {
        let source = source(
            r#"impl RusToKModule for Demo { fn name(&self) -> &'static str { "broken\q" } }"#
                .into(),
        );
        assert!(extract_runtime_string_method(&source, "name").is_err());
    }

    #[test]
    fn unresolved_expression_cannot_read_the_next_method() {
        let source = source(
            r#"impl RusToKModule for Demo {
                fn slug(&self) -> &'static str { unresolved() }
                fn name(&self) -> &'static str { "Demo" }
            }"#
            .into(),
        );
        assert!(extract_runtime_string_method(&source, "slug").is_err());
        assert_eq!(
            extract_runtime_string_method(&source, "name").unwrap(),
            "Demo"
        );
    }

    #[test]
    fn accounting_runtime_metadata_resolves_the_owner_constant() {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/modules/rustok-accounting");
        let mut manifest = load_module_package_manifest(&root.join("rustok-module.toml")).unwrap();
        validate_module_runtime_metadata_contract("accounting", &manifest, &root).unwrap();
        manifest.module.slug = "other".into();
        let error =
            validate_module_runtime_metadata_contract("accounting", &manifest, &root).unwrap_err();
        assert!(error.to_string().contains("slug mismatch"));
    }
}
