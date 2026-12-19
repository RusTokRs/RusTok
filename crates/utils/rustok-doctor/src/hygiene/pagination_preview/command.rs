use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path},
};

use serde::Serialize;

use crate::report::{output_error, text_value};

use super::{Bounds, Evidence, Owner, observe};

const MAX_SOURCE_BYTES: u64 = 512 * 1024;
const SCOPE: &str = "owner-selected source review; not Rust type resolution or a safety proof";

pub(crate) fn usage(stdout: &mut impl Write) -> std::io::Result<()> {
    writeln!(
        stdout,
        "Usage: cargo xtask doctor pagination-review --path FILE --owner IMPL::METHOD [--input NAME:TYPE --dto FILE] [--json]"
    )
}

fn identifier(value: &str) -> bool {
    syn::parse_str::<syn::Ident>(value).is_ok() && !value.starts_with("r#")
}

fn pair<'a>(value: &'a str, separator: &str, flag: &str) -> Result<(&'a str, &'a str), String> {
    value
        .split_once(separator)
        .filter(|(left, right)| identifier(left) && identifier(right))
        .ok_or_else(|| format!("invalid {flag}: expected two plain Rust identifiers"))
}

fn rust_source(root: &Path, input: &str) -> Result<String, String> {
    let path = Path::new(input);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
        || path.extension().and_then(|ext| ext.to_str()) != Some("rs")
    {
        return Err(format!(
            "expected an in-workspace relative Rust source path: {input}"
        ));
    }
    let canonical =
        fs::canonicalize(root.join(path)).map_err(|e| format!("cannot read {input}: {e}"))?;
    if !canonical.starts_with(root)
        || !fs::metadata(&canonical)
            .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_SOURCE_BYTES)
    {
        return Err(format!(
            "expected a regular Rust file within the workspace, at most {MAX_SOURCE_BYTES} bytes: {input}"
        ));
    }
    let mut source = String::new();
    File::open(canonical)
        .and_then(|file| file.take(MAX_SOURCE_BYTES + 1).read_to_string(&mut source))
        .map_err(|error| format!("cannot read {input}: {error}"))?;
    if source.len() as u64 > MAX_SOURCE_BYTES {
        return Err(format!(
            "Rust source exceeds {MAX_SOURCE_BYTES} bytes: {input}"
        ));
    }
    Ok(source)
}

#[derive(Serialize)]
struct Factor {
    min: String,
    max: String,
}

impl From<Bounds> for Factor {
    fn from(Bounds(min, max): Bounds) -> Self {
        // Decimal strings preserve u64 bounds for JSON readers using doubles.
        Self {
            min: min.to_string(),
            max: max.to_string(),
        }
    }
}

#[derive(Serialize)]
struct Candidate {
    line: usize,
    start_byte: usize,
    end_byte: usize,
    page_factor: Factor,
    page_size_factor: Factor,
}

impl Candidate {
    fn new(source: &str, evidence: Evidence) -> Self {
        let start_byte = evidence.expression.start;
        let line = source.as_bytes()[..start_byte]
            .iter()
            .filter(|&&byte| byte == b'\n')
            .count()
            + 1;
        Self {
            line,
            start_byte,
            end_byte: evidence.expression.end,
            page_factor: evidence.page_factor.into(),
            page_size_factor: evidence.size_factor.into(),
        }
    }
}

#[derive(Serialize)]
struct Advisory<'a> {
    status: &'static str,
    scope: &'static str,
    source: &'a str,
    owner: &'a str,
    dto_source: &'a str,
    input_type: &'a str,
    input_name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate: Option<Candidate>,
}

pub(crate) fn run(root: &Path, args: &[String], stdout: &mut impl Write) -> Result<i32, String> {
    let mut flags = BTreeMap::new();
    let mut json = false;
    let mut iter = args.iter().map(String::as_str);
    while let Some(flag) = iter.next() {
        if flag == "--json" && !json {
            json = true;
            continue;
        }
        if !matches!(flag, "--path" | "--owner" | "--input" | "--dto") || flags.contains_key(flag) {
            return Err(format!(
                "unexpected or duplicate pagination-review option: {flag}"
            ));
        }
        let value = iter
            .next()
            .filter(|s| !s.starts_with('-') && !s.trim().is_empty())
            .ok_or_else(|| format!("{flag} requires a value"))?;
        flags.insert(flag, value);
    }
    let path = *flags
        .get("--path")
        .ok_or("pagination-review requires --path")?;
    let owner = *flags
        .get("--owner")
        .ok_or("pagination-review requires --owner IMPL::METHOD")?;
    let (implementation, method) = pair(owner, "::", "--owner")?;
    let (input_name, input_type, dto_path) = match (flags.get("--input"), flags.get("--dto")) {
        (None, None) => ("self", implementation, path),
        (Some(input), Some(dto)) => {
            let (name, ty) = pair(input, ":", "--input")?;
            (name, ty, *dto)
        }
        _ => return Err("--input NAME:TYPE and --dto FILE must be supplied together".to_owned()),
    };
    let root = fs::canonicalize(root).map_err(|e| format!("cannot resolve workspace root: {e}"))?;
    let source = rust_source(&root, path)?;
    let declaration = if path == dto_path {
        None
    } else {
        Some(rust_source(&root, dto_path)?)
    };
    let candidate = observe(
        &source,
        declaration.as_deref().unwrap_or(&source),
        Owner {
            implementation,
            method,
            input_type,
            input_name,
        },
    )
    .map_err(|e| format!("pagination review unavailable for {owner}: {e}"))?
    .map(|e| Candidate::new(&source, e));
    let advisory = Advisory {
        status: if candidate.is_some() {
            "review-candidate"
        } else {
            "no-candidate"
        },
        scope: SCOPE,
        source: path,
        owner,
        dto_source: dto_path,
        input_type,
        input_name,
        candidate,
    };
    if json {
        serde_json::to_writer_pretty(&mut *stdout, &advisory).map_err(output_error)?;
        writeln!(stdout).map_err(output_error)?;
    } else if let Some(candidate) = &advisory.candidate {
        writeln!(
            stdout,
            "{}:{}: review unchecked pagination offset in {owner}: the modeled factor bounds can exceed u64 when multiplied",
            text_value(path), candidate.line,
        ).map_err(output_error)?;
        writeln!(
            stdout,
            "  page factor {}..={}, page-size factor {}..={} (declared by {} in {})",
            candidate.page_factor.min,
            candidate.page_factor.max,
            candidate.page_size_factor.min,
            candidate.page_size_factor.max,
            text_value(input_type),
            text_value(dto_path),
        )
        .map_err(output_error)?;
        writeln!(stdout, "  {SCOPE}").map_err(output_error)?;
    } else {
        writeln!(
            stdout,
            "{}: no candidate for {owner} ({SCOPE})",
            text_value(path)
        )
        .map_err(output_error)?;
    }
    Ok(0)
}
