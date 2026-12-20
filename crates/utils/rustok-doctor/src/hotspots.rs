use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io::{self, BufRead, Write};
use std::path::Path;

use serde::{Serialize, Serializer};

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

fn measure_source(reader: &mut dyn BufRead) -> io::Result<(usize, bool)> {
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

type RankedFile = (Reverse<usize>, String, bool);

struct RankedFiles<'a>(&'a [RankedFile]);

impl Serialize for RankedFiles<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Entry<'a> {
            file: &'a str,
            kind: &'static str,
            lines: usize,
        }

        serializer.collect_seq(self.0.iter().map(|(Reverse(lines), path, test)| Entry {
            file: path,
            kind: if *test { "test" } else { "source" },
            lines: *lines,
        }))
    }
}

// Keep the existing alphabetical JSON field order, including for streamed files.
#[derive(Serialize)]
struct HotspotsReport<'a> {
    excluded_generated: usize,
    excluded_vendor: usize,
    files: RankedFiles<'a>,
    ranked_files: usize,
    selected_files: usize,
    target: &'a str,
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
    // Rank by descending line count and ascending path. The heap keeps
    // the worst retained entry at its root, ready to be replaced.
    let keep_all = top >= targets.len();
    let mut files = Vec::new();
    let mut best = BinaryHeap::new();
    let mut total = 0;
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
        let (lines, generated) = source_reader.with_source(target, measure_source)?;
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
        total += 1;
        let file = (
            Reverse(lines),
            crate::source::report_path(&target.path),
            test,
        );
        if keep_all {
            files.push(file);
        } else if best.len() < top {
            best.push(file);
        } else if let Some(mut worst) = best.peek_mut()
            && file < *worst
        {
            *worst = file;
        }
    }
    source_reader.finish()?;
    if keep_all {
        files.sort_unstable();
    } else {
        files = best.into_sorted_vec();
    }
    if json {
        let payload = HotspotsReport {
            excluded_generated,
            excluded_vendor,
            files: RankedFiles(&files),
            ranked_files: total,
            selected_files: targets.len(),
            target: description,
        };
        serde_json::to_writer_pretty(&mut *stdout, &payload).map_err(report::output_error)?;
        stdout.write_all(b"\n").map_err(report::output_error)?;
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
        for (Reverse(lines), path, test) in files {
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
