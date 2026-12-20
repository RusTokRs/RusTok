use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;

use crate::{discovery, report};

const GENERATED_HEADER_LINES: usize = 20;

fn generated_marker(comment: &str) -> bool {
    let comment = comment.to_ascii_lowercase();
    ["@generated", "do not edit", "automatically generated"]
        .iter()
        .any(|marker| comment.contains(marker))
}

fn comment_start(text: &str) -> bool {
    text.starts_with("//") || text.starts_with("/*") || text.starts_with('*')
}

fn generated_header(source: &str) -> bool {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let len = source
        .split_inclusive('\n')
        .take(GENERATED_HEADER_LINES)
        .map(str::len)
        .sum();
    let header = &source[..len];
    // Ordinary headers need neither lexical views nor scanning the body.
    if !header
        .lines()
        .map(str::trim_start)
        .any(|text| comment_start(text) && generated_marker(text))
    {
        return false;
    }

    // A raw or multiline string can look like a comment on its own line.
    // The marker must be on the actual leading comment, not in code or
    // literal text. The lexical views keep byte offsets aligned.
    crate::source::lex(header).lines().iter().any(|line| {
        let text = line.original.trim_start();
        let start = line.original.len() - text.len();
        comment_start(text)
            && line
                .comment
                .get(start..)
                .is_some_and(|comment| comment_start(comment) && generated_marker(comment))
    })
}

fn measure_working_file(path: &Path) -> io::Result<(usize, bool)> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut header = String::new();
    let mut lines = 0;
    while lines < GENERATED_HEADER_LINES && reader.read_line(&mut header)? != 0 {
        lines += 1;
    }

    // Validate UTF-8 through EOF, including generated files, without keeping
    // the body in memory. Reuse the same allocation for every remaining line.
    let mut line = String::new();
    while reader.read_line(&mut line)? != 0 {
        lines += 1;
        line.clear();
    }
    Ok((lines, generated_header(&header)))
}

pub(crate) fn run(
    root: &Path,
    targets: &[discovery::Target],
    description: &str,
    top: usize,
    json: bool,
    stdout: &mut impl Write,
) -> Result<i32, String> {
    let mut source_reader = discovery::SourceReader::new(root);
    let mut files = Vec::new();
    let mut excluded_generated = 0usize;
    let mut excluded_vendor = 0usize;
    for target in targets {
        let vendor = target.path.components().any(|part| {
            let name = part.as_os_str().to_string_lossy().to_ascii_lowercase();
            name == "vendor"
                || name == "vendored"
                || name.starts_with("vendored-")
                || name.starts_with("vendored_")
        });
        if vendor {
            excluded_vendor += 1;
            continue;
        }
        let (lines, generated) = if target.blob.is_some() {
            let source = source_reader.read(target)?;
            let generated = generated_header(&source);
            let lines = if generated { 0 } else { source.lines().count() };
            (lines, generated)
        } else {
            measure_working_file(&root.join(&target.path))
                .map_err(|error| format!("{}: {error}", target.path.display()))?
        };
        if generated {
            excluded_generated += 1;
            continue;
        }
        let test = target.path.components().any(|part| {
            matches!(
                part.as_os_str().to_str(),
                Some("tests" | "benches" | "fixtures")
            )
        }) || target
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name == "test.rs"
                    || name == "tests.rs"
                    || name.ends_with("_test.rs")
                    || name.ends_with("_tests.rs")
            });
        files.push((crate::source::report_path(&target.path), lines, test));
    }
    source_reader.finish()?;
    files.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let total = files.len();
    files.truncate(top);
    if json {
        let files: Vec<_> = files
            .iter()
            .map(|(path, lines, test)| {
                serde_json::json!({
                    "file": path, "lines": lines, "kind": if *test { "test" } else { "source" }
                })
            })
            .collect();
        writeln!(stdout, "{}", serde_json::to_string_pretty(&serde_json::json!({
            "target": description, "selected_files": targets.len(), "ranked_files": total,
            "excluded_generated": excluded_generated, "excluded_vendor": excluded_vendor, "files": files
        })).map_err(|error| error.to_string())?).map_err(report::output_error)?;
    } else {
        writeln!(
            stdout,
            "Large Rust files — {}",
            report::text_value(description)
        )
        .map_err(report::output_error)?;
        writeln!(
            stdout,
            "Ranked {total} files, excluded {excluded_generated} generated and {excluded_vendor} vendored files."
        )
        .map_err(report::output_error)?;
        for (path, lines, test) in files {
            writeln!(
                stdout,
                "{lines:>7}  {}  {}",
                if test { "test  " } else { "source" },
                report::text_value(&path)
            )
            .map_err(report::output_error)?;
        }
    }
    Ok(0)
}
