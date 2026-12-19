use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

// The legacy boolean still determines reporting. Retain a bounded origin
// alongside it; ambiguous provenance never masquerades as an exact witness.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum FormatOrigin {
    Static,
    One(Range<usize>),
    Multiple,
}

impl FormatOrigin {
    fn dynamic(&self) -> bool {
        !matches!(self, Self::Static)
    }

    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Static, value) | (value, Self::Static) => value,
            (Self::One(a), Self::One(b)) if a == b => Self::One(a),
            _ => Self::Multiple,
        }
    }

    fn endpoints(&self, sink: Range<usize>) -> Option<(Range<usize>, Range<usize>)> {
        match self {
            Self::One(source) => Some((source.clone(), sink)),
            _ => None,
        }
    }
}

macro_rules! re {
    ($pattern:expr) => {{
        static REGEX: std::sync::LazyLock<::regex::Regex> =
            std::sync::LazyLock::new(|| ::regex::Regex::new($pattern).expect("valid SQL rule"));
        &*REGEX
    }};
}

fn close(open: u8) -> Option<u8> {
    match open {
        b'(' => Some(b')'),
        b'[' => Some(b']'),
        b'{' => Some(b'}'),
        _ => None,
    }
}

/// Candidate column-filtered triggers in SQL literals, reported at `AFTER`.
/// Migration ordering, database dialect, and BEFORE triggers require owner review.
pub(super) fn column_update_triggers(code: &str, syntax: &str) -> Vec<usize> {
    let trigger = re!(
        r"(?is)\bCREATE\s+(?:OR\s+REPLACE\s+)?(?:CONSTRAINT\s+)?TRIGGER\s+[^;]{1,512}?\b(AFTER\s+UPDATE\s+OF\s+[^;]{1,512}?\s+ON\b)"
    );
    trigger
        .captures_iter(code)
        .filter_map(|capture| {
            let create = capture.get(0)?;
            let after = capture.get(1)?;
            // Rust literals are present in code but masked in syntax. Rust comments
            // are masked in both, so this also excludes source-code comments.
            (syntax.as_bytes().get(create.start()) == Some(&b' ')
                && syntax.as_bytes().get(after.start()) == Some(&b' '))
            .then_some(after.start())
        })
        .collect()
}

fn literal(value: &str) -> bool {
    let value = value.trim();
    if matches!(value, "true" | "false")
        || re!(r"^[+-]?\d[\d_]*(?:[iu](?:\d+|size))?$").is_match(value)
    {
        return true;
    }
    // Checking just the first and last quote also accepts expressions such
    // as "prefix".to_owned() + input + "suffix".
    syn::parse_str::<syn::LitStr>(value).is_ok()
}

fn dynamic_format(code: &str, syntax: &str, opening: usize) -> Option<usize> {
    let mut closings = vec![
        syntax
            .as_bytes()
            .get(opening)
            .and_then(|byte| close(*byte))?,
    ];
    let mut end = None;
    let mut arguments = Vec::new();
    let mut start = opening + 1;
    for (offset, delimiter) in syntax.bytes().enumerate().skip(start) {
        if let Some(end) = close(delimiter) {
            closings.push(end);
        } else if closings.last() == Some(&delimiter) {
            closings.pop();
            if closings.is_empty() {
                arguments.push(code[start..offset].trim());
                end = Some(offset + 1);
                break;
            }
        } else if delimiter == b',' && closings.len() == 1 {
            arguments.push(code[start..offset].trim());
            start = offset + 1;
        }
    }
    if !closings.is_empty() || arguments.is_empty() {
        return None;
    }
    let mut explicit_names = BTreeSet::new();
    for argument in arguments.iter().skip(1) {
        let mut value = *argument;
        if value.is_empty() {
            continue;
        }
        if let Some(capture) = re!(r"^\s*([A-Za-z_]\w*)\s*=\s*").captures(value) {
            explicit_names.insert(capture[1].to_owned());
            // INVARIANT: capture matched, group 0 always present.
            value = &value[capture.get(0).expect("assignment exists").end()..];
        }
        if !literal(value) {
            return end;
        }
    }
    let template = arguments[0].replace("{{", "").replace("}}", "");
    re!(r"\{([A-Za-z_]\w*)[:}]")
        .captures_iter(&template)
        .any(|capture| !explicit_names.contains(&capture[1]))
        .then_some(end)
        .flatten()
}

pub(super) fn check(
    code: &str,
    syntax: &str,
    depth: usize,
    base: usize,
    bindings: &mut BTreeMap<usize, BTreeMap<String, FormatOrigin>>,
) -> Option<(usize, Option<(Range<usize>, Range<usize>)>)> {
    let declaration =
        re!(r"^\s*let\s+(?:mut\s+)?([A-Za-z_]\w*)(?:\s*:\s*[^=;]+)?\s*=\s*").captures(syntax);
    let is_declaration = declaration.is_some();
    let assignment = declaration.or_else(|| re!(r"^\s*([A-Za-z_]\w*)\s*=\s*").captures(syntax));
    let format_call = re!(r"(?:(?:std|alloc)::)?format\s*!\s*[({\[]");
    let origin = |found: regex::Match<'_>| {
        dynamic_format(code, syntax, found.end() - 1).map_or(FormatOrigin::Static, |end| {
            FormatOrigin::One(base + found.start()..base + end)
        })
    };
    if let Some(assignment) = assignment {
        let name = &assignment[1];
        // INVARIANT: assignment matched, group 0 always present.
        let after = assignment.get(0).expect("assignment exists").end();
        // An equality comparison is not an assignment.
        if !syntax[after..].starts_with('=') {
            let format = format_call
                .find_at(syntax, after)
                .filter(|found| found.start() == after);
            let existing_depth = bindings
                .iter()
                .rev()
                .find_map(|(scope_depth, scope)| scope.contains_key(name).then_some(*scope_depth));
            // Read the nearest source binding before introducing a shadow or
            // updating the destination. Restrict propagation to a complete,
            // direct alias expression; arbitrary calls are not modeled.
            let alias = re!(r"^\s*&?\s*([A-Za-z_]\w*)\s*(?:\.\s*clone\s*\(\s*\)\s*)?;")
                .captures(&syntax[after..])
                .and_then(|capture| {
                    bindings
                        .values()
                        .rev()
                        .find_map(|scope| scope.get(&capture[1]).cloned())
                });
            // Keep declaration ownership even for initially unknown values.
            if is_declaration || format.is_some() || existing_depth.is_some() || alias.is_some() {
                let dynamic = format.map_or_else(|| alias.unwrap_or(FormatOrigin::Static), origin);
                if is_declaration {
                    bindings
                        .entry(depth)
                        .or_default()
                        .insert(name.to_owned(), dynamic);
                } else if let Some(owner_depth) = existing_depth {
                    // Assignment updates the existing binding, not a new shadow.
                    // A nested write may be conditional: do not erase earlier
                    // dynamic evidence on a path we cannot prove executes.
                    let scope = bindings.entry(owner_depth).or_default();
                    if owner_depth == depth {
                        scope.insert(name.to_owned(), dynamic);
                    } else if dynamic.dynamic() {
                        let prior = scope.get(name).cloned().unwrap_or(FormatOrigin::Static);
                        scope.insert(name.to_owned(), prior.merge(dynamic));
                    }
                } else {
                    bindings
                        .entry(depth)
                        .or_default()
                        .insert(name.to_owned(), dynamic);
                }
            }
        }
    }
    // Track only direct, leading string-shaped mutations. In particular,
    // an append in a nested scope can add dynamic evidence to an outer
    // binding, but a conditional clear cannot prove it is gone.
    let push = re!(r"^\s*([A-Za-z_]\w*)\s*\.\s*push_str\s*\(\s*&?\s*").captures(syntax);
    let append = re!(r"^\s*([A-Za-z_]\w*)\s*\+=\s*&?\s*").captures(syntax);
    let is_push = push.is_some();
    if let Some(mutation) = push.or(append) {
        let name = &mutation[1];
        // INVARIANT: a matched capture has group zero.
        let after = mutation.get(0).expect("mutation exists").end();
        let value = &syntax[after..];
        let direct = format_call
            .find_at(syntax, after)
            .filter(|found| found.start() == after)
            .map_or(FormatOrigin::Static, origin);
        let dynamic = if direct.dynamic() {
            direct
        } else {
            let alias = if is_push {
                re!(r"^([A-Za-z_]\w*)\s*,?\s*\)\s*;").captures(value)
            } else {
                re!(r"^([A-Za-z_]\w*)\s*;").captures(value)
            };
            alias
                .and_then(|capture| {
                    bindings
                        .values()
                        .rev()
                        .find_map(|scope| scope.get(&capture[1]))
                        .cloned()
                })
                .unwrap_or(FormatOrigin::Static)
        };
        if dynamic.dynamic() {
            let owner = bindings
                .iter()
                .rev()
                .find_map(|(scope_depth, scope)| scope.contains_key(name).then_some(*scope_depth))
                .unwrap_or(depth);
            let scope = bindings.entry(owner).or_default();
            let prior = scope.get(name).cloned().unwrap_or(FormatOrigin::Static);
            scope.insert(name.to_owned(), prior.merge(dynamic));
        }
    }
    if let Some(clear) = re!(r"^\s*([A-Za-z_]\w*)\s*\.\s*clear\s*\(\s*\)\s*;").captures(syntax) {
        let name = &clear[1];
        if let Some((owner, scope)) = bindings
            .iter_mut()
            .rev()
            .find(|(_, scope)| scope.contains_key(name))
            && *owner == depth
        {
            scope.insert(name.to_owned(), FormatOrigin::Static);
        }
    }
    let first_line_end = syntax.find('\n').unwrap_or(syntax.len());
    for call in re!(r"\.\s*execute_unprepared\s*\(\s*&?\s*").find_iter(syntax) {
        if call.start() > first_line_end {
            break;
        }
        let method_start = call.start()
            + syntax[call.start()..call.end()]
                .find("execute_unprepared")
                .expect("SQL call regex contains its method");
        let sink = base + method_start..base + method_start + "execute_unprepared".len();
        if let Some(found) = format_call
            .find_at(syntax, call.end())
            .filter(|found| found.start() == call.end())
        {
            let direct = origin(found);
            if direct.dynamic() {
                return Some((base + call.start(), direct.endpoints(sink.clone())));
            }
        }
        if let Some(argument) = re!(r"^([A-Za-z_]\w*)\s*,?\s*\)").captures(&syntax[call.end()..]) {
            for scope in bindings.values().rev() {
                if let Some(dynamic) = scope.get(&argument[1]) {
                    if dynamic.dynamic() {
                        return Some((base + call.start(), dynamic.endpoints(sink)));
                    }
                    break;
                }
            }
        }
    }
    None
}

// D04.1 dataflow producer, compiled but not approved for default reporting.
pub(super) mod flow_preview {
    use super::super::{Confidence, Evidence, Finding, flow_diagnostics, parity_preview::Witness};
    use crate::{catalog::rule::RAW_SQL_INTERP, dataflow};
    use std::path::Path;

    // Render independently from legacy findings. Keep the existing public
    // lexical evidence label for compatibility; the byte-level dataflow
    // witness remains private until the public schema is explicitly reviewed.
    pub(in crate::hygiene) fn project_findings(
        path: &Path,
        original: &str,
        witnesses: &[Witness],
    ) -> Option<Vec<Finding>> {
        let views = crate::source::lex(original);
        let lines = views.lines();
        let file = crate::source::report_path(path);
        let mut findings = BTreeMap::new();
        for witness in witnesses
            .iter()
            .filter(|w| w.key.0 == RAW_SQL_INTERP.id() && !w.excluded)
        {
            let line = lines.get(witness.key.1.checked_sub(1)?)?;
            if witness.anchor < line.start
                || witness.anchor >= line.start + line.original.len()
                || original.as_bytes().get(witness.anchor) != Some(&b'.')
                || original.get(witness.sink.clone()) != Some("execute_unprepared")
                || !original
                    .get(witness.source.clone())
                    .is_some_and(|text| !text.is_empty())
            {
                return None;
            }
            let contract = flow_diagnostics::RAW_SQL;
            let finding = Finding {
                pattern_id: contract.rule.id(),
                rule_name: contract.name,
                severity: contract.severity,
                confidence: Confidence::Heuristic,
                file: file.clone(),
                line: witness.key.1,
                content: line.code.trim().to_owned(),
                message: contract.message.to_owned(),
                suggested_fix: Some(contract.fix.to_owned()),
                evidence: Evidence::Lexical,
            };
            // A public line key cannot silently collapse multiple witnesses.
            if findings.insert(finding.line, finding).is_some() {
                return None;
            }
        }
        Some(findings.into_values().collect())
    }
    use std::{
        cell::Cell,
        collections::{BTreeMap, BTreeSet},
        ops::Range,
    };
    use syn::{Expr, parse::Parser, punctuated::Punctuated, spanned::Spanned, visit::Visit};

    #[derive(Debug, PartialEq, Eq)]
    struct Candidate {
        rule_id: &'static str,
        sink: Range<usize>,
        call_anchor: usize,
        conditional: bool,
        formats: Vec<Range<usize>>,
    }

    #[derive(Default)]
    struct Preview {
        candidates: Vec<Candidate>,
        incomplete: bool,
        incomplete_stages: BTreeSet<&'static str>,
        incomplete_path_lines: Vec<usize>,
    }

    // These are syntactic candidates only: a macro of this name may be
    // shadowed, and the method receiver's type is not resolved.
    fn format_argument(mut expr: &Expr) -> Option<&syn::ExprMacro> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Reference(value) if value.attrs.is_empty() && value.mutability.is_none() => {
                    expr = &value.expr;
                }
                Expr::Macro(value) if value.attrs.is_empty() => {
                    let path = &value.mac.path;
                    if path
                        .segments
                        .iter()
                        .any(|part| !matches!(&part.arguments, syn::PathArguments::None))
                    {
                        return None;
                    }
                    let mut segments = path.segments.iter();
                    let first = segments.next()?;
                    let valid = if first.ident == "format" {
                        path.leading_colon.is_none() && segments.next().is_none()
                    } else if first.ident == "std" || first.ident == "alloc" {
                        segments.next().is_some_and(|part| part.ident == "format")
                            && segments.next().is_none()
                    } else {
                        false
                    };
                    return valid.then_some(value);
                }
                _ => return None,
            }
        }
        None
    }

    // Parse complete AST arguments rather than splitting token text at commas.
    // This recognizes literal arguments, named assignments, escaped braces,
    // implicit captures and named width/precision counts. It is not macro
    // expansion or a compiler check of format-string validity.
    fn static_argument(expr: &Expr) -> bool {
        match expr {
            Expr::Lit(value) if value.attrs.is_empty() => matches!(
                &value.lit,
                syn::Lit::Str(_)
                    | syn::Lit::Bool(_)
                    | syn::Lit::Int(_)
                    | syn::Lit::Float(_)
                    | syn::Lit::Char(_)
                    | syn::Lit::Byte(_)
            ),
            Expr::Unary(value)
                if value.attrs.is_empty() && matches!(&value.op, syn::UnOp::Neg(_)) =>
            {
                matches!(value.expr.as_ref(), Expr::Lit(lit) if lit.attrs.is_empty()
                    && matches!(&lit.lit, syn::Lit::Int(_) | syn::Lit::Float(_)))
            }
            _ => false,
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    struct FormatAnalysis {
        dynamic: bool,
        // Only the plain Display subset is eligible for a static reset.
        // More complex format specifications may be recognized without
        // claiming type compatibility or a compiler-valid expansion.
        plain: bool,
    }

    struct FormatArguments<'a> {
        positional: Vec<&'a Expr>,
        named: BTreeMap<String, &'a Expr>,
        used_positional: BTreeSet<usize>,
        used_named: BTreeSet<String>,
        next: usize,
        dynamic: bool,
    }

    impl FormatArguments<'_> {
        fn reference(&mut self, argument: &str, count: bool) -> Option<()> {
            let value = if argument.is_empty() || argument.bytes().all(|byte| byte.is_ascii_digit())
            {
                let index = if argument.is_empty() {
                    let index = self.next;
                    self.next = self.next.checked_add(1)?;
                    index
                } else {
                    argument.parse::<usize>().ok()?
                };
                let value = *self.positional.get(index)?;
                self.used_positional.insert(index);
                value
            } else if re!(r"^[\p{XID_Start}_]\p{XID_Continue}*$").is_match(argument) {
                if let Some(&value) = self.named.get(argument) {
                    self.used_named.insert(argument.to_owned());
                    value
                } else {
                    // An implicit capture is unresolved runtime input.
                    self.dynamic = true;
                    return Some(());
                }
            } else {
                return None;
            };
            if count && static_argument(value) {
                // Width and precision counts are usize, not arbitrary
                // literals. Unsuffixed integer inference is permitted.
                if !matches!(value, Expr::Lit(lit) if matches!(&lit.lit,
                    syn::Lit::Int(number) if matches!(number.suffix(), "" | "usize")
                        && number.base10_parse::<usize>().is_ok()))
                {
                    return None;
                }
            }
            self.dynamic |= !static_argument(value);
            Some(())
        }

        fn specification(&mut self, spec: &str) -> Option<()> {
            // Bounded conventional format grammar, not macro expansion:
            // fill/alignment, flags, width, precision and standard types.
            // '*' precision consumes an implicit argument before the value.
            let captures = re!(r"^(?:(?:[^{}\n])?[<^>])?[+-]?#?0?(?P<width>[0-9]+(?:\$)?|[\p{XID_Start}_]\p{XID_Continue}*\$)?(?:\.(?P<precision>\*|[0-9]+(?:\$)?|[\p{XID_Start}_]\p{XID_Continue}*\$))?(?:\?|x\?|X\?|[boxXpeE])?$")
                .captures(spec)?;
            if let Some(width) = captures.name("width") {
                if let Some(reference) = width.as_str().strip_suffix('$') {
                    self.reference(reference, true)?;
                } else {
                    width.as_str().parse::<usize>().ok()?;
                }
            }
            if let Some(precision) = captures.name("precision") {
                let precision = precision.as_str();
                if precision == "*" {
                    self.reference("", true)?;
                } else if let Some(reference) = precision.strip_suffix('$') {
                    self.reference(reference, true)?;
                } else {
                    precision.parse::<usize>().ok()?;
                }
            }
            Some(())
        }
    }

    fn format_analysis(mac: &syn::Macro) -> Option<FormatAnalysis> {
        let args = Punctuated::<Expr, syn::Token![,]>::parse_terminated
            .parse2(mac.tokens.clone())
            .ok()?;
        let Expr::Lit(template) = args.first()? else {
            return None;
        };
        if !template.attrs.is_empty() {
            return None;
        }
        let syn::Lit::Str(template) = &template.lit else {
            return None;
        };
        if !template.suffix().is_empty() {
            return None;
        }
        let mut arguments = FormatArguments {
            positional: Vec::new(),
            named: BTreeMap::new(),
            used_positional: BTreeSet::new(),
            used_named: BTreeSet::new(),
            next: 0,
            dynamic: false,
        };
        for argument in args.iter().skip(1) {
            if let Expr::Assign(assignment) = argument {
                let Expr::Path(path) = assignment.left.as_ref() else {
                    return None;
                };
                if path.qself.is_some() || !path.attrs.is_empty() || !assignment.attrs.is_empty() {
                    return None;
                }
                let name = path.path.get_ident()?.to_string();
                if arguments
                    .named
                    .insert(name, assignment.right.as_ref())
                    .is_some()
                {
                    return None;
                }
            } else {
                // Rust requires positional arguments before named ones.
                if !arguments.named.is_empty() {
                    return None;
                }
                arguments.positional.push(argument);
            }
        }
        let template = template.value();
        let bytes = template.as_bytes();
        let mut plain = true;
        let mut cursor = 0;
        while cursor < bytes.len() {
            match bytes[cursor] {
                brace @ (b'{' | b'}') if bytes.get(cursor + 1) == Some(&brace) => cursor += 2,
                b'{' => {
                    let end = cursor + 1 + template[cursor + 1..].find('}')?;
                    let field = &template[cursor + 1..end];
                    if field.contains('{') {
                        return None;
                    }
                    let (argument, spec) = field.split_once(':').unwrap_or((field, ""));
                    let argument = argument.trim();
                    plain &= spec.is_empty();
                    arguments.specification(spec)?;
                    arguments.reference(argument, false)?;
                    cursor = end + 1;
                }
                b'}' => return None,
                _ => cursor += 1,
            }
        }
        // Missing, duplicate and unused explicit arguments must not be
        // interpreted as a successful static replacement.
        if arguments.used_positional.len() != arguments.positional.len()
            || arguments.used_named.len() != arguments.named.len()
        {
            return None;
        }
        Some(FormatAnalysis {
            dynamic: arguments.dynamic,
            plain,
        })
    }

    fn owned_format(mut expr: &Expr, mac: &syn::ExprMacro) -> bool {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Macro(value) => return std::ptr::eq(value, mac),
                // A borrowed format is not an owned replacement.
                _ => return false,
            }
        }
        false
    }

    fn absolute_string(path: &syn::Path, method: Option<&str>) -> bool {
        if path.leading_colon.is_none()
            || path.segments.len() != 3 + usize::from(method.is_some())
            || path
                .segments
                .iter()
                .any(|part| !matches!(&part.arguments, syn::PathArguments::None))
        {
            return false;
        }
        let mut parts = path.segments.iter();
        parts
            .next()
            .is_some_and(|part| part.ident == "std" || part.ident == "alloc")
            && parts.next().is_some_and(|part| part.ident == "string")
            && parts.next().is_some_and(|part| part.ident == "String")
            && match method {
                Some(method) => parts.next().is_some_and(|part| part.ident == method),
                None => true,
            }
    }

    fn reset_pattern(pattern: &syn::Pat) -> bool {
        let syn::Pat::Type(typed) = pattern else {
            return false;
        };
        let syn::Type::Path(ty) = typed.ty.as_ref() else {
            return false;
        };
        typed.attrs.is_empty() && ty.qself.is_none() && absolute_string(&ty.path, None)
    }

    // Local item declarations and imports can shadow module constants without
    // appearing as ordinary local bindings. Exclude those names before granting
    // any external-path exemption.
    fn static_string_constant_names(file: &syn::File) -> BTreeSet<String> {
        #[derive(Default)]
        struct NestedNames {
            names: BTreeSet<String>,
            ambiguous_scope: bool,
        }

        impl NestedNames {
            fn collect_use_tree(&mut self, tree: &syn::UseTree) {
                match tree {
                    syn::UseTree::Path(path) => self.collect_use_tree(&path.tree),
                    syn::UseTree::Name(name) => {
                        self.names.insert(name.ident.to_string());
                    }
                    syn::UseTree::Rename(rename) => {
                        self.names.insert(rename.rename.to_string());
                    }
                    syn::UseTree::Group(group) => {
                        for item in &group.items {
                            self.collect_use_tree(item);
                        }
                    }
                    syn::UseTree::Glob(_) => self.ambiguous_scope = true,
                }
            }
        }

        impl<'ast> Visit<'ast> for NestedNames {
            fn visit_stmt(&mut self, statement: &'ast syn::Stmt) {
                if let syn::Stmt::Item(item) = statement {
                    match item {
                        syn::Item::Const(item) => {
                            self.names.insert(item.ident.to_string());
                        }
                        syn::Item::Static(item) => {
                            self.names.insert(item.ident.to_string());
                        }
                        syn::Item::Use(item) => self.collect_use_tree(&item.tree),
                        syn::Item::Mod(_) => self.ambiguous_scope = true,
                        _ => {}
                    }
                }
                syn::visit::visit_stmt(self, statement);
            }
        }

        let mut nested = NestedNames::default();
        for item in &file.items {
            if matches!(item, syn::Item::Mod(module) if module.content.is_some()) {
                nested.ambiguous_scope = true;
            }
            nested.visit_item(item);
        }
        if nested.ambiguous_scope {
            return BTreeSet::new();
        }

        file.items
            .iter()
            .filter_map(|item| {
                let syn::Item::Const(item) = item else {
                    return None;
                };
                let name = item.ident.to_string();
                let string_reference = matches!(
                    item.ty.as_ref(),
                    syn::Type::Reference(reference)
                        if reference.mutability.is_none()
                            && matches!(reference.elem.as_ref(), syn::Type::Path(path)
                                if path.qself.is_none() && path.path.is_ident("str"))
                );
                let string_literal = matches!(
                    item.expr.as_ref(),
                    Expr::Lit(literal)
                        if literal.attrs.is_empty() && matches!(&literal.lit, syn::Lit::Str(_))
                );
                (item.attrs.is_empty()
                    && string_reference
                    && string_literal
                    && !nested.names.contains(&name))
                .then_some(name)
            })
            .collect()
    }

    fn is_static_string_constant_path(expr: &Expr, names: &BTreeSet<String>) -> bool {
        let Expr::Path(path) = expr else {
            return false;
        };
        path.attrs.is_empty()
            && path.qself.is_none()
            && path.path.leading_colon.is_none()
            && path.path.segments.len() == 1
            && path.path.segments.first().is_some_and(|segment| {
                matches!(&segment.arguments, syn::PathArguments::None)
                    && names.contains(&segment.ident.to_string())
            })
    }

    fn preview(original: &str) -> Result<Preview, syn::Error> {
        preview_bounded(original, 500_000)
    }

    fn preview_bounded(original: &str, format_work: usize) -> Result<Preview, syn::Error> {
        let file = syn::parse_file(original)?;
        let Some(map) = dataflow::SourceMap::new(original, &file) else {
            return Ok(Preview {
                incomplete: true,
                incomplete_stages: BTreeSet::from(["source-map"]),
                ..Preview::default()
            });
        };
        let mut result = Preview::default();
        let static_string_constants = static_string_constant_names(&file);
        // Bound classification work across definitions and direct arguments.
        let remaining = Cell::new(format_work);
        let source_span_incomplete = Cell::new(false);
        let unresolved_path_span_incomplete = Cell::new(false);
        let format_work_incomplete = Cell::new(false);
        let format_analysis_incomplete = Cell::new(false);
        let sink_span_incomplete = Cell::new(false);
        let classify = |expr: &Expr| -> dataflow::Classification<(usize, usize)> {
            use dataflow::Classification::{Candidate, Independent, Unknown};
            let Some(value) = format_argument(expr) else {
                return Unknown;
            };
            let Some(format) = map.range(value.mac.span()) else {
                source_span_incomplete.set(true);
                return Unknown;
            };
            let Some(left) = remaining.get().checked_sub(format.len()) else {
                remaining.set(0);
                format_work_incomplete.set(true);
                return Unknown;
            };
            remaining.set(left);
            // Only absolute std/alloc paths opt into replacement. A
            // shadowable macro name is still an opaque RHS. Dynamic qualified
            // formatting contributes its own direct origin, not unrelated
            // local properties. This is a syntactic preview contract.
            let independent = value.mac.path.leading_colon.is_some()
                && value.mac.path.segments.len() == 2
                && owned_format(expr, value);
            match format_analysis(&value.mac) {
                Some(analysis) if independent && analysis.dynamic => {
                    Independent(Some((format.start, format.end)))
                }
                Some(analysis) if analysis.dynamic => Candidate((format.start, format.end)),
                Some(analysis) if independent && analysis.plain => Independent(None),
                Some(_) => Unknown,
                None => {
                    format_analysis_incomplete.set(true);
                    Unknown
                }
            }
        };
        fn select(expr: &Expr) -> Option<&Expr> {
            let Expr::MethodCall(call) = expr else {
                return None;
            };
            if call.method != "execute_unprepared" || call.args.len() != 1 {
                return None;
            }
            call.args.first()
        }
        // Name/shape candidates only: the engine retains unknown effects,
        // and neither String identity nor overloaded AddAssign is proven.
        fn select_mutation(expr: &Expr) -> Option<(&Expr, Option<&Expr>)> {
            match expr {
                Expr::MethodCall(call)
                    if call.attrs.is_empty()
                        && call.method == "push_str"
                        && call.turbofish.is_none()
                        && call.args.len() == 1 =>
                {
                    Some((call.receiver.as_ref(), Some(call.args.first()?)))
                }
                Expr::MethodCall(call)
                    if call.attrs.is_empty()
                        && call.method == "clear"
                        && call.turbofish.is_none()
                        && call.args.is_empty() =>
                {
                    Some((call.receiver.as_ref(), None))
                }
                Expr::Call(call) if call.attrs.is_empty() && call.args.len() == 1 => {
                    let Expr::Path(path) = call.func.as_ref() else {
                        return None;
                    };
                    let Expr::Reference(reference) = call.args.first()? else {
                        return None;
                    };
                    (path.qself.is_none()
                        && path.attrs.is_empty()
                        && absolute_string(&path.path, Some("clear"))
                        && reference.mutability.is_some()
                        && reference.attrs.is_empty())
                    .then_some((call.args.first()?, None))
                }
                Expr::Binary(binary)
                    if binary.attrs.is_empty() && matches!(binary.op, syn::BinOp::AddAssign(_)) =>
                {
                    Some((binary.left.as_ref(), Some(binary.right.as_ref())))
                }
                _ => None,
            }
        }
        let policy = dataflow::MutationPolicy {
            select: select_mutation,
            reset_pattern,
        };
        let (flow_incomplete_stages, unresolved_path_spans) =
            dataflow::visit_completed_calls_with_unresolved(
                &file,
                classify,
                Some(policy),
                select,
                |expr| is_static_string_constant_path(expr, &static_string_constants),
                |expr, properties, conditional| {
                    let Expr::MethodCall(call) = expr else {
                        return;
                    };
                    let Some(sink) = map.range(call.method.span()) else {
                        sink_span_incomplete.set(true);
                        return;
                    };
                    let Some(dot) = map.range(call.dot_token.span) else {
                        sink_span_incomplete.set(true);
                        return;
                    };
                    let formats = properties
                        .into_iter()
                        .map(|(start, end)| start..end)
                        .collect();
                    result.candidates.push(Candidate {
                        rule_id: RAW_SQL_INTERP.id(),
                        sink,
                        call_anchor: dot.start,
                        conditional,
                        formats,
                    });
                },
            );
        for span in unresolved_path_spans {
            if let Some(range) = map.range(span) {
                let line = original[..range.start]
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count()
                    + 1;
                result.incomplete_path_lines.push(line);
            } else {
                unresolved_path_span_incomplete.set(true);
            }
        }
        result.incomplete_path_lines.sort_unstable();
        result.incomplete_path_lines.dedup();
        result.incomplete_stages.extend(flow_incomplete_stages);
        for (incomplete, stage) in [
            (source_span_incomplete.get(), "format-source-span"),
            (
                unresolved_path_span_incomplete.get(),
                "sql-unresolved-path-span",
            ),
            (format_work_incomplete.get(), "format-work-budget"),
            (format_analysis_incomplete.get(), "format-argument-analysis"),
            (sink_span_incomplete.get(), "sql-sink-span"),
        ] {
            if incomplete {
                result.incomplete_stages.insert(stage);
            }
        }
        result.incomplete = !result.incomplete_stages.is_empty();
        result
            .candidates
            .sort_by_key(|candidate| candidate.sink.start);
        result
            .candidates
            .dedup_by_key(|candidate| candidate.sink.start);
        Ok(result)
    }

    // The lexical producer reports per line, while the preview reports
    // per sink span. Compare at their common rule/line granularity and
    // retain multiplicity separately. Never merge these into public findings.
    #[derive(Debug, PartialEq, Eq)]
    pub(in crate::hygiene) struct Parity {
        pub(in crate::hygiene) legacy_only: Vec<usize>,
        pub(in crate::hygiene) preview_only: Vec<usize>,
        pub(in crate::hygiene) shared: Vec<usize>,
        pub(in crate::hygiene) multiple_preview_sinks: Vec<(usize, usize)>,
        pub(in crate::hygiene) excluded_preview_lines: Vec<usize>,
        pub(in crate::hygiene) conditional_lines: Vec<usize>,
        pub(in crate::hygiene) split_call_lines: Vec<(usize, usize)>,
        pub(in crate::hygiene) incomplete: bool,
        pub(in crate::hygiene) incomplete_stages: BTreeSet<&'static str>,
        pub(in crate::hygiene) incomplete_path_lines: Vec<usize>,
        pub(in crate::hygiene) witnesses: Vec<super::super::parity_preview::Witness>,
    }

    #[cfg(test)]
    fn compare_fixture(original: &str) -> Result<Parity, syn::Error> {
        compare_fixture_at(std::path::Path::new("src/service.rs"), original)
    }

    #[cfg(test)]
    fn compare_fixture_at(path: &std::path::Path, original: &str) -> Result<Parity, syn::Error> {
        let observed = super::super::parity_preview::Observed::scan(path, original);
        compare_observed(original, &observed)
    }

    pub(in crate::hygiene) fn compare_observed(
        original: &str,
        observed: &super::super::parity_preview::Observed,
    ) -> Result<Parity, syn::Error> {
        Ok(compare_preview(original, observed, preview(original)?))
    }

    fn compare_preview(
        original: &str,
        observed: &super::super::parity_preview::Observed,
        preview: Preview,
    ) -> Parity {
        let incomplete_path_lines = preview.incomplete_path_lines.clone();
        let eligible = &observed.sql;
        let legacy: BTreeSet<_> = observed
            .legacy
            .iter()
            .filter(|(rule, _)| *rule == RAW_SQL_INTERP.id())
            .map(|(_, line)| *line)
            .collect();
        let starts: Vec<_> = std::iter::once(0)
            .chain(original.match_indices('\n').map(|(index, _)| index + 1))
            .collect();
        let mut counts = BTreeMap::new();
        let mut excluded = BTreeSet::new();
        let mut optional = BTreeSet::new();
        let mut split = BTreeSet::new();
        let mut witnesses = Vec::new();
        let line_at = |offset| starts.partition_point(|start| *start <= offset);
        for candidate in preview.candidates {
            // The lexical regex starts at the dot. Retain the method span
            // separately instead of moving source evidence to fit parity.
            let line = line_at(candidate.call_anchor);
            let method_line = line_at(candidate.sink.start);
            let is_excluded = !eligible.contains(&line);
            for source in &candidate.formats {
                witnesses.push(super::super::parity_preview::Witness {
                    key: (candidate.rule_id, line),
                    source: source.clone(),
                    sink: candidate.sink.clone(),
                    excluded: is_excluded,
                    anchor: candidate.call_anchor,
                    conditional: candidate.conditional,
                    guard_uncertain: None,
                });
            }
            if is_excluded {
                excluded.insert(line);
                continue;
            }
            if candidate.conditional {
                optional.insert(line);
            }
            if line != method_line {
                split.insert((line, method_line));
            }
            *counts.entry(line).or_insert(0usize) += 1;
        }
        let preview_lines: BTreeSet<_> = counts.keys().copied().collect();
        let mut incomplete_stages = preview.incomplete_stages;
        if observed.parse_failed {
            incomplete_stages.insert("legacy-scan-parse");
        }
        Parity {
            legacy_only: legacy.difference(&preview_lines).copied().collect(),
            preview_only: preview_lines.difference(&legacy).copied().collect(),
            shared: legacy.intersection(&preview_lines).copied().collect(),
            multiple_preview_sinks: counts.into_iter().filter(|(_, count)| *count > 1).collect(),
            excluded_preview_lines: excluded.into_iter().collect(),
            conditional_lines: optional.into_iter().collect(),
            split_call_lines: split.into_iter().collect(),
            incomplete: preview.incomplete || observed.parse_failed,
            incomplete_stages,
            incomplete_path_lines,
            witnesses,
        }
    }

    #[test]
    fn parity_observes_actual_path_eligibility() {
        let text = r#"fn f(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", value));
}"#;
        for path in [
            "tests/query.rs",
            "src/query_tests.rs",
            "migration/src/m20260101_query.rs",
        ] {
            let result = compare_fixture_at(std::path::Path::new(path), text).unwrap();
            assert!(result.shared.is_empty(), "{path}: {result:?}");
            assert!(result.legacy_only.is_empty(), "{path}: {result:?}");
            assert!(result.preview_only.is_empty(), "{path}: {result:?}");
            assert_eq!(result.excluded_preview_lines, [2], "{path}");
        }
        // SQL has no build-file or vendored exclusion in the legacy rule.
        for path in ["build.rs", "examples/query.rs", "src/vendored/query.rs"] {
            let result = compare_fixture_at(std::path::Path::new(path), text).unwrap();
            assert_eq!(result.shared, [2], "{path}: {result:?}");
        }
    }

    #[test]
    fn parity_keeps_production_calls_outside_test_scopes() {
        let text = r#"#[cfg(test)]
mod tests {
    fn f(db: Db, value: i32) {
        db.execute_unprepared(&format!("SELECT {}", value));
    }
}
fn production(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", value));
}"#;
        let result = compare_fixture(text).unwrap();
        assert_eq!(result.shared, [8]);
        assert!(result.legacy_only.is_empty());
        assert!(result.preview_only.is_empty());
    }

    #[test]
    fn conditional_is_reported_separately_from_unconditional_coverage() {
        let text = r#"#[cfg(feature = "query")]
fn f(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", value));
}"#;
        let result = compare_fixture(text).unwrap();
        assert_eq!(result.shared, [3]);
        assert_eq!(result.conditional_lines, [3]);
    }

    #[test]
    fn optional_local_operand_retains_positive_evidence_on_enabled_path() {
        let text = r#"fn f(db: Db, value: i32) {
    let sql = format!("SELECT {}", value);
    #[cfg(feature = "query")]
    db.execute_unprepared(&sql);
}"#;
        let result = compare_fixture(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.shared, [4]);
        assert_eq!(result.conditional_lines, [4]);
    }

    #[test]
    fn optional_shadow_is_not_resolved_as_the_outer_binding() {
        let text = r#"fn f(db: Db, value: i32) {
    let sql = format!("SELECT {}", value);
    #[cfg(feature = "query")]
    let sql = "SELECT 1";
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(result.incomplete);
        assert!(result.candidates.is_empty());
    }

    #[test]
    fn conditional_appends_and_resets_keep_enabled_and_disabled_paths() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql: ::std::string::String = ::std::format!("SELECT 1");
    #[cfg(feature = "query")]
    { sql.push_str(&format!(" {}", value)); }
    #[cfg(feature = "reset")]
    { sql.clear(); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert!(!result.candidates[0].conditional);
    }

    #[test]
    fn nested_conditional_direct_format_has_conditional_call_metadata() {
        let text = r#"fn f(db: Db, value: i32) {
    #[cfg(feature = "query")]
    { db.execute_unprepared(&format!("SELECT {}", value)); }
    db.execute_unprepared(&format!("DELETE {}", value));
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 2);
        assert!(result.candidates[0].conditional);
        assert!(!result.candidates[1].conditional);
    }

    #[test]
    fn unresolved_sink_operand_is_incomplete_not_proof_of_absence() {
        let result = preview("fn f(db: Db) { db.execute_unprepared(&EXTERNAL_SQL); }").unwrap();
        assert!(result.incomplete);
        assert!(result.candidates.is_empty());
    }

    #[test]
    fn split_call_anchor_and_method_evidence_remain_distinct() {
        let text = r#"fn f(db: Db, value: i32) {
    db
        .
        execute_unprepared(&format!("SELECT {}", value));
}"#;
        let result = preview(text).unwrap();
        let candidate = &result.candidates[0];
        assert_eq!(&text[candidate.sink.clone()], "execute_unprepared");
        assert_eq!(&text[candidate.call_anchor..candidate.call_anchor + 1], ".");
        let comparison = compare_fixture(text).unwrap();
        assert_eq!(comparison.split_call_lines, [(3, 4)]);
        assert_eq!(comparison.preview_only, [3]);
    }

    #[test]
    fn absolute_static_replacement_drops_only_destination_origins() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = ::std::format!("SELECT {}", value);
    let other = ::std::format!("DELETE {}", value);
    sql = ::std::format!("SELECT {}", 1);
    db.execute_unprepared(&sql);
    db.execute_unprepared(&other);
    sql = ::alloc::format!("SELECT {}", value);
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 2);
        assert_eq!(result.candidates[0].formats.len(), 1);
        assert!(text[result.candidates[0].formats[0].clone()].contains("DELETE"));
        assert_eq!(result.candidates[1].formats.len(), 1);
        assert!(text[result.candidates[1].formats[0].clone()].contains("alloc::format"));
    }

    #[test]
    fn shadowable_static_format_does_not_claim_independent_replacement() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = ::std::format!("SELECT {}", value);
    sql = format!("SELECT {}", 1);
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
    }

    #[test]
    fn conditional_static_replacement_retains_other_path() {
        let text = r#"fn f(db: Db, flag: bool, value: i32) {
    let mut sql = ::std::format!("SELECT {}", value);
    if flag { sql = ::std::format!("SELECT 1"); }
    db.execute_unprepared(&sql);
    if flag { sql = ::std::format!("SELECT 2"); }
    else { sql = ::std::format!("SELECT 3"); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(
            result.candidates[0].sink.start,
            text.find("execute_unprepared").unwrap()
        );
    }

    #[test]
    fn parity_reports_shared_lines_and_multiple_sinks_without_duplicate_findings() {
        let text = r#"fn f(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", value)); db.execute_unprepared(&format!("SELECT {}", value));
}"#;
        let result = compare_fixture(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.shared, [2]);
        assert!(result.legacy_only.is_empty());
        assert!(result.preview_only.is_empty());
        assert_eq!(result.multiple_preview_sinks, [(2, 2)]);
    }

    #[test]
    fn parity_distinguishes_unreachable_and_new_format_candidates() {
        let text = r#"fn f(db: Db, width: usize) {
    db.execute_unprepared(&format!("{:width$}", 1));
    return;
    db.execute_unprepared(&format!("SELECT {width}"));
}"#;
        let result = compare_fixture(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.preview_only, [2]);
        assert_eq!(result.legacy_only, [4]);
    }

    #[test]
    fn parity_carries_incomplete_coverage_without_declaring_agreement() {
        let result = compare_fixture(
            "fn f(db: Db) { db.execute_unprepared(&format!(concat!(\"SELECT \", \"1\"))); }",
        )
        .unwrap();
        assert!(result.incomplete);
    }

    #[test]
    fn direct_dynamic_formats_reuse_rule_identity_and_original_spans() {
        let text = r##"fn f(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", value));
    db.execute_unprepared(&std::format!(r#"SELECT {id}"#, id = value));
    db.execute_unprepared(&format!("SELECT {value}"));
}"##;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 3);
        for candidate in result.candidates {
            assert_eq!(candidate.rule_id, "P-RAW-SQL-INTERP");
            assert_eq!(&text[candidate.sink], "execute_unprepared");
            assert_eq!(candidate.formats.len(), 1);
            assert!(text[candidate.formats[0].clone()].contains("format!"));
        }
    }

    #[test]
    fn static_formats_and_unrelated_calls_do_not_become_candidates() {
        let text = r#"fn f(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", 1));
    db.execute_unprepared(&format!("SELECT {id}", id = "literal"));
    db.execute_unprepared(&format!("SELECT '{{value}}'"));
    db.execute_prepared(&format!("SELECT {}", value));
    db.execute_unprepared("SELECT 1");
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert!(result.candidates.is_empty());
    }

    #[test]
    fn completed_cfg_excludes_detached_calls_and_retains_branch_candidates() {
        let text = r#"fn f(db: Db, flag: bool, value: i32) {
    if flag { db.execute_unprepared(&format!("SELECT {}", value)); }
    return;
    db.execute_unprepared(&format!("DELETE {}", value));
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert!(text[result.candidates[0].formats[0].clone()].contains("SELECT"));
    }

    #[test]
    fn same_line_sinks_are_distinct_and_public_report_stays_lexical() {
        let text = r#"fn f(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", value)); db.execute_unprepared(&format!("SELECT {}", value));
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 2);
        assert_ne!(result.candidates[0].sink, result.candidates[1].sink);
        let findings = crate::scan_source(std::path::Path::new("src/service.rs"), text);
        assert_eq!(
            findings
                .iter()
                .filter(|finding| finding.pattern_id == RAW_SQL_INTERP.id())
                .count(),
            1
        );
    }

    #[test]
    fn static_tuple_sql_binding_is_not_an_unresolved_dynamic_origin() {
        let text = r#"async fn f(db: Db, backend: Backend) -> Result<(), Error> {
    let (drop_trigger, _invalid_sql) = match backend {
        Backend::Postgres => ("DROP TRIGGER IF EXISTS guard", "SELECT COUNT(*)"),
        Backend::Sqlite => ("DROP TRIGGER IF EXISTS guard", "SELECT COUNT(*)"),
        _ => return Err(error()),
    };
    db.execute_unprepared(drop_trigger).await?;
    Ok(())
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete, "static tuple SQL was marked incomplete");
        assert!(
            result.candidates.is_empty(),
            "static tuple SQL produced candidates"
        );
    }

    #[test]
    fn static_sql_array_iteration_is_not_an_unresolved_dynamic_origin() {
        let text = r#"async fn f(db: Db, backend: Backend) -> Result<(), Error> {
    let statements: &[&str] = match backend {
        Backend::Postgres => &["CREATE TRIGGER guard", "DROP TRIGGER guard"],
        Backend::Sqlite => &["CREATE TRIGGER guard"],
        _ => return Err(error()),
    };
    for sql in statements {
        db.execute_unprepared(sql).await?;
    }
    Ok(())
}"#;
        let result = preview(text).unwrap();
        assert!(
            !result.incomplete,
            "static array SQL loop was marked incomplete"
        );
        assert!(
            result.candidates.is_empty(),
            "static array SQL loop produced candidates"
        );
    }

    #[test]
    fn static_sql_direct_array_iteration_is_not_an_unresolved_dynamic_origin() {
        let text = r#"async fn f(db: Db) -> Result<(), Error> {
    for sql in ["CREATE TRIGGER guard", "DROP TRIGGER guard"] {
        db.execute_unprepared(sql).await?;
    }
    Ok(())
}"#;
        let result = preview(text).unwrap();
        assert!(
            !result.incomplete,
            "static direct SQL array loop was marked incomplete"
        );
        assert!(
            result.candidates.is_empty(),
            "static direct SQL array loop produced candidates"
        );
    }

    #[test]
    fn module_string_constants_are_known_static_sql_inputs() {
        let text = r#"
const STATIC_SQL: &str = "SELECT 1";
async fn f(db: Db) -> Result<(), Error> {
    db.execute_unprepared(STATIC_SQL).await?;
    Ok(())
}
"#;
        let result = preview(text).unwrap();
        assert!(
            !result.incomplete,
            "file-local string constant was marked incomplete"
        );
        assert!(
            result.candidates.is_empty(),
            "static SQL constant produced a dynamic candidate"
        );
    }

    #[test]
    fn local_shadow_of_module_string_constant_keeps_dynamic_origin() {
        let text = r#"
const STATIC_SQL: &str = "SELECT 1";
async fn f(db: Db, value: i32) -> Result<(), Error> {
    let STATIC_SQL = format!("SELECT {}", value);
    db.execute_unprepared(STATIC_SQL).await?;
    Ok(())
}
"#;
        let result = preview(text).unwrap();
        assert!(
            !result.incomplete,
            "local shadow was treated as an external constant"
        );
        assert_eq!(
            result.candidates.len(),
            1,
            "local dynamic SQL origin was lost"
        );
    }

    #[test]
    fn local_item_shadow_of_module_string_constant_remains_incomplete() {
        let text = r#"
const STATIC_SQL: &str = "SELECT 1";
fn f(db: Db) {
    const STATIC_SQL: &str = "SELECT 2";
    db.execute_unprepared(STATIC_SQL);
}
"#;
        let result = preview(text).unwrap();
        assert!(
            result.incomplete,
            "local const item shadow must not use the module constant proof",
        );
        assert!(
            result
                .incomplete_stages
                .contains("completed-call-unresolved-local-path"),
        );
    }

    #[test]
    fn captured_shadow_of_module_string_constant_remains_incomplete() {
        let text = r#"
const STATIC_SQL: &str = "SELECT 1";
fn f(db: Db, value: i32) {
    let STATIC_SQL = format!("SELECT {}", value);
    let run = || db.execute_unprepared(STATIC_SQL);
}
"#;
        let result = preview(text).unwrap();
        assert!(
            result.incomplete,
            "captured local path must remain unresolved"
        );
        assert!(
            result
                .incomplete_stages
                .contains("completed-call-unresolved-local-path"),
        );
    }

    #[test]
    fn unresolved_sql_path_reports_its_original_line() {
        let text = "fn f(db: Db) {\n    db.execute_unprepared(missing);\n}";
        let result = preview(text).unwrap();
        assert!(
            result.incomplete,
            "unresolved SQL path must remain incomplete"
        );
        assert_eq!(result.incomplete_path_lines.as_slice(), &[2]);
    }

    #[test]
    fn local_assignment_borrow_and_clone_keep_format_origin() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = "SELECT 1";
    sql = format!("SELECT {}", value);
    let copied = sql;
    let cloned = copied.clone();
    let borrowed = &cloned;
    db.execute_unprepared(borrowed);
    db.execute_unprepared(&cloned);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 2);
        for candidate in result.candidates {
            assert_eq!(candidate.formats.len(), 1);
            assert_eq!(
                &text[candidate.formats[0].clone()],
                r#"format!("SELECT {}", value)"#
            );
        }
    }

    #[test]
    fn literal_replacement_and_shadowing_do_not_resurrect_old_value() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = format!("SELECT {}", value);
    { let sql = "SELECT 1"; db.execute_unprepared(sql); }
    db.execute_unprepared(&sql);
    sql = "SELECT 2";
    db.execute_unprepared(sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert!(text[result.candidates[0].sink.end..].starts_with("(&sql)"));
    }

    #[test]
    fn branch_join_retains_all_positive_format_origins() {
        let text = r#"fn f(db: Db, flag: bool, value: i32) {
    let sql;
    if flag { sql = format!("SELECT {}", value); }
    else { sql = format!("DELETE {}", value); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].formats.len(), 2);
        assert!(text[result.candidates[0].formats[0].clone()].contains("SELECT"));
        assert!(text[result.candidates[0].formats[1].clone()].contains("DELETE"));
    }

    #[test]
    fn zero_iteration_and_backedge_keep_possible_positive_not_a_proof() {
        let text = r#"fn f(db: Db, flag: bool, value: i32) {
    let mut sql = "SELECT 1";
    while flag { sql = format!("SELECT {}", value); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
    }

    #[test]
    fn append_candidates_keep_direct_and_local_fragment_origins() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = "SELECT";
    sql.push_str(&format!(" {}", value));
    let fragment = format!(" WHERE id = {}", value);
    sql += &fragment;
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].formats.len(), 2);
    }

    #[test]
    fn append_to_inner_shadow_does_not_add_evidence_to_outer_receiver() {
        let text = r#"fn f(db: Db, value: i32) {
    let sql = "SELECT 1";
    { let mut sql = "SELECT"; sql.push_str(&format!(" {}", value));
      db.execute_unprepared(&sql); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
    }

    #[test]
    fn conditional_and_loop_appends_keep_possible_origins() {
        let text = r#"fn f(db: Db, flag: bool, value: i32) {
    let mut sql = "SELECT";
    if flag { sql.push_str(&format!(" {}", value)); }
    while flag { sql += &format!(" {}", value); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].formats.len(), 2);
    }

    #[test]
    fn static_append_and_unknown_clear_do_not_invent_or_erase_evidence() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = "SELECT";
    sql.push_str(" 1");
    db.execute_unprepared(&sql);
    sql += &format!(" {}", value);
    sql.clear();
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(
            result.candidates[0].sink.start,
            text.rfind("execute_unprepared").unwrap()
        );
    }

    #[test]
    fn append_through_mutable_alias_reaches_original_sql_after_scope_exit() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = ::std::string::String::new();
    {
        let alias = &mut sql;
        alias.push_str(&format!("SELECT {}", value));
    }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].formats.len(), 1);
    }

    #[test]
    fn alias_replacement_does_not_send_append_to_old_target() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut first = ::std::string::String::new();
    let mut second = ::std::string::String::new();
    let mut alias = &mut first;
    alias = &mut second;
    alias.push_str(&format!("SELECT {}", value));
    db.execute_unprepared(&first);
    db.execute_unprepared(&second);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(
            result.candidates[0].sink.start,
            text.rfind("execute_unprepared").unwrap()
        );
    }

    #[test]
    fn explicit_string_clear_resets_only_the_selected_local() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql: ::std::string::String = format!("SELECT {}", value);
    let other: ::std::string::String = format!("DELETE {}", value);
    sql.clear();
    db.execute_unprepared(&sql);
    db.execute_unprepared(&other);
    sql.push_str(&format!("SELECT {}", value));
    db.execute_unprepared(&sql);
    ::std::string::String::clear(&mut sql);
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 2);
        assert!(text[result.candidates[0].sink.end..].starts_with("(&other)"));
        assert!(text[result.candidates[1].sink.end..].starts_with("(&sql)"));
    }

    #[test]
    fn conditional_clear_keeps_uncleared_path_and_both_branches_reset() {
        let text = r#"fn f(db: Db, flag: bool, value: i32) {
    let mut sql: ::std::string::String = format!("SELECT {}", value);
    if flag { sql.clear(); }
    db.execute_unprepared(&sql);
    if flag { sql.clear(); } else { sql.clear(); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(
            result.candidates[0].sink.start,
            text.find("execute_unprepared").unwrap()
        );
    }

    #[test]
    fn shadowed_type_and_reference_clear_are_not_strong_resets() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql: String = format!("SELECT {}", value);
    sql.clear();
    db.execute_unprepared(&sql);
    let alias = &mut sql;
    ::std::string::String::clear(&mut alias);
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 2);
    }

    #[test]
    fn format_captures_and_escaped_braces_use_actual_template() {
        let text = r##"fn f(db: Db, value: i32, width: usize, precision: usize) {
    db.execute_unprepared(&format!("{{{value}}}"));
    db.execute_unprepared(&format!("{:width$}", 1));
    db.execute_unprepared(&format!("{:.precision$}", 1.0));
    db.execute_unprepared(&format!("\u{7b}value\u{7d}"));
    db.execute_unprepared(&format!("{0:width$}", 1, width = 4));
    db.execute_unprepared(&format!(r#"{{value}}"#));
    db.execute_unprepared(&format!("{:.2}", -1.5));
}"##;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 4);
    }

    #[test]
    fn format_argument_indices_counts_and_usage_are_checked() {
        fn check(source: &str) -> Option<FormatAnalysis> {
            let mac: syn::Macro = syn::parse_str(source).unwrap();
            format_analysis(&mac)
        }
        for source in [
            r#"format!("{}")"#,
            r#"format!("{2}", 1)"#,
            r#"format!("{0}", 1, 2)"#,
            r#"format!("literal", unused = 1)"#,
            r#"format!("{id}", id = 1, id = 2)"#,
            r#"format!("{id} {}", id = 1, 2)"#,
            r#"format!("{:.*}", 1)"#,
            r#"format!("{:width$}", 1, width = "x")"#,
            r#"format!("{:invalid}", 1)"#,
            r#"format!("{:.missing}", 1)"#,
        ] {
            assert_eq!(check(source), None, "{source}");
        }
        for source in [
            r#"format!("{0} {} {id}", 1, id = "literal")"#,
            r#"format!("{{}} {0:1$}", 1, 3)"#,
            r#"format!("{:.*}", 2, 1.5)"#,
            r#"format!("{1:.*}", 2, 1.5)"#,
        ] {
            assert_eq!(
                check(source).map(|analysis| analysis.dynamic),
                Some(false),
                "{source}"
            );
        }
        for source in [
            r#"format!("{value}")"#,
            r#"format!("{0:width$}", 1)"#,
            r#"format!("{:.*}", precision, 1.5)"#,
            r#"format!("{0:.1$}", 1.5, precision)"#,
        ] {
            assert_eq!(
                check(source).map(|analysis| analysis.dynamic),
                Some(true),
                "{source}"
            );
        }
    }

    #[test]
    fn unsupported_static_replacements_preserve_previous_positive_origin() {
        for replacement in [
            r#"::std::format!("{}")"#,
            r#"::std::format!("{2}", 1)"#,
            r#"::std::format!("literal", 1)"#,
            r#"::std::format!("{:unrecognized}", 1)"#,
        ] {
            let text = format!(
                r#"fn f(db: Db, value: i32) {{
                let mut sql = ::std::format!("SELECT {{}}", value);
                sql = {replacement};
                db.execute_unprepared(&sql);
            }}"#
            );
            let result = preview(&text).unwrap();
            assert!(result.incomplete, "{replacement}");
            assert_eq!(result.candidates.len(), 1, "{replacement}");
            assert!(
                result.candidates[0]
                    .formats
                    .iter()
                    .any(|range| text[range.clone()].contains("SELECT"))
            );
        }
    }

    #[test]
    fn nonplain_and_borrowed_static_formats_do_not_clear_positive_origin() {
        for replacement in [
            r#"::std::format!("{:.2}", 1.5)"#,
            r#"&::std::format!("{}", 1)"#,
        ] {
            let text = format!(
                r#"fn f(db: Db, value: i32) {{
                let mut sql = ::std::format!("SELECT {{}}", value);
                sql = {replacement};
                db.execute_unprepared(&sql);
            }}"#
            );
            let result = preview(&text).unwrap();
            assert_eq!(result.candidates.len(), 1, "{replacement}");
            assert!(
                result.candidates[0]
                    .formats
                    .iter()
                    .any(|range| text[range.clone()].contains("SELECT"))
            );
        }
    }

    #[test]
    fn unsupported_format_template_marks_preview_incomplete() {
        let result = preview(
            "fn f(db: Db) { db.execute_unprepared(&format!(concat!(\"SELECT \", \"1\"))); }",
        )
        .unwrap();
        assert!(result.incomplete);
        assert!(
            result
                .incomplete_stages
                .contains("format-argument-analysis")
        );
    }

    #[test]
    fn format_budget_exhaustion_retains_completed_direct_evidence() {
        let text = r#"fn f(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", value));
    db.execute_unprepared(&format!("SELECT {}", value));
}"#;
        let budget = r#"format!("SELECT {}", value)"#.len();
        let observed = super::super::parity_preview::Observed::scan(
            std::path::Path::new("src/service.rs"),
            text,
        );
        let result = compare_preview(text, &observed, preview_bounded(text, budget).unwrap());
        assert!(result.incomplete, "{result:?}");
        assert!(
            result.incomplete_stages.contains("format-work-budget"),
            "{result:?}"
        );
        assert_eq!(result.shared, [2]);
        assert_eq!(result.legacy_only, [3]);
        assert_eq!(result.witnesses.len(), 1);
        assert_eq!(
            &text[result.witnesses[0].source.clone()],
            r#"format!("SELECT {}", value)"#
        );
    }

    #[test]
    fn parse_failure_is_not_an_empty_completed_scan() {
        assert!(preview("fn f( {").is_err());
    }
}
