use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ffi::OsStr;
use std::io::{self, BufRead, Write};
use std::path::Path;

use serde::{Serialize, Serializer};

use crate::{discovery, report};

const GENERATED_HEADER_LINES: usize = 20;
// Avoid carrying an unusually large header's capacity across files.
const MAX_REUSABLE_HEADER_BYTES: usize = 64 * 1024;

fn generated_marker(comment: &str) -> bool {
    // ASCII case folding does not require allocating another copy of the
    // bounded header (or of each leading comment). Only candidate first
    // bytes can begin a marker; the remaining bytes must match exactly
    // under the existing ASCII-insensitive comparison.
    let bytes = comment.as_bytes();
    for (index, &byte) in bytes.iter().enumerate() {
        let marker: &[u8] = match byte {
            b'@' => b"@generated",
            b'd' | b'D' => b"do not edit",
            b'a' | b'A' => b"automatically generated",
            _ => continue,
        };
        if bytes[index..]
            .get(..marker.len())
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(marker))
        {
            return true;
        }
    }
    false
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
    // A block-comment continuation need not begin with a delimiter.
    if !generated_marker(header) {
        return false;
    }

    // Code preserves literal contents and masks comments. Only look for
    // markers in actual comment text before the first non-whitespace code
    // on each physical line, excluding trailing comments after code.
    crate::source::any_leading_comment(header, generated_marker)
}

fn measure_source(reader: &mut dyn BufRead, header: &mut Vec<u8>) -> io::Result<(usize, bool)> {
    // The generated-file decision needs the complete lexical header, not
    // a truncated prefix. Bound only this retained portion of the source.
    let limit = crate::source::MAX_RUST_SOURCE_BYTES as usize;
    header.clear();
    let mut lines = 0usize;
    while lines < GENERATED_HEADER_LINES {
        let remaining = limit - header.len();
        let bytes = discovery::append_bounded_line(reader, header, limit)?;
        if bytes == 0 {
            break;
        }
        if bytes > remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("hotspots generated header exceeds {limit} byte limit"),
            ));
        }
        lines += 1;
    }
    let generated = generated_header(std::str::from_utf8(header).map_err(invalid_utf8)?);
    // Reuse ordinary header capacity, but release larger allocations
    // before streaming the body or advancing to the next selected file.
    if header.capacity() > MAX_REUSABLE_HEADER_BYTES {
        *header = Vec::new();
    } else {
        header.clear();
    }
    // Validate the entire body even for generated files. An individual
    // physical line can be arbitrarily large, so read fixed-size chunks.
    let body_lines = count_body_lines(reader)?;
    Ok((add_lines(lines, body_lines)?, generated))
}

fn invalid_utf8(error: std::str::Utf8Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

fn add_lines(lines: usize, additional: usize) -> io::Result<usize> {
    lines
        .checked_add(additional)
        .ok_or_else(|| io::Error::other("hotspots line count exceeds platform capacity"))
}

fn count_body_lines(reader: &mut dyn BufRead) -> io::Result<usize> {
    let mut buffer = [0u8; 8192];
    let mut carried = 0;
    let mut lines = 0;
    let mut unterminated = false;
    loop {
        let read = match reader.read(&mut buffer[carried..]) {
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if read == 0 {
            if carried != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "incomplete UTF-8 sequence at end of hotspots source",
                ));
            }
            return add_lines(lines, usize::from(unterminated));
        }
        let end = carried + read;
        let fresh = &buffer[carried..end];
        lines = add_lines(lines, fresh.iter().filter(|&&byte| byte == b'\n').count())?;
        unterminated = !fresh.ends_with(b"\n");
        carried = match std::str::from_utf8(&buffer[..end]) {
            Ok(_) => 0,
            Err(error) if error.error_len().is_none() => {
                // UTF-8 permits at most three pending bytes of an incomplete
                // code point. Revalidate them together with the next chunk.
                let start = error.valid_up_to();
                buffer.copy_within(start..end, 0);
                end - start
            }
            Err(error) => return Err(invalid_utf8(error)),
        };
    }
}

type RankedFile<'a> = (Reverse<usize>, Cow<'a, str>, bool);

// The line count is the primary sort key. A strictly shorter candidate
// cannot replace the worst entry in a full heap, irrespective of its
// rendered path or test classification. Equal counts still need the
// complete tuple comparison.
fn can_enter_top(best: &BinaryHeap<RankedFile<'_>>, top: usize, lines: usize) -> bool {
    if best.len() < top {
        return true;
    }
    best.peek().is_some_and(|worst| Reverse(lines) <= worst.0)
}

// A candidate with an equal line count still needs its reported path.
// If that pair is already worse, test classification cannot change admission.
fn can_enter_top_path(
    best: &BinaryHeap<RankedFile<'_>>,
    top: usize,
    lines: usize,
    path: &str,
) -> bool {
    if best.len() < top {
        return true;
    }
    best.peek()
        .is_some_and(|worst| (Reverse(lines), path) <= (worst.0, worst.1.as_ref()))
}

struct RankedFiles<'a>(&'a [RankedFile<'a>]);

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

fn vendored_component(name: &OsStr) -> bool {
    // ASCII bytes are preserved by OsStr's native encoding. Non-ASCII
    // suffixes do not change the existing ASCII-only prefix match.
    let name = name.as_encoded_bytes();
    if name.eq_ignore_ascii_case(b"vendor") {
        return true;
    }
    let Some(prefix) = name.get(..8) else {
        return false;
    };
    let suffix = name.get(8);
    prefix.eq_ignore_ascii_case(b"vendored") && matches!(suffix, None | Some(b'-' | b'_'))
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
    let mut header = Vec::new();
    // Rank by descending line count and ascending path. The heap keeps
    // the worst retained entry at its root, ready to be replaced.
    let keep_all = top >= targets.len();
    let mut files = Vec::new();
    let mut best = BinaryHeap::new();
    let mut total = 0;
    let mut excluded_generated = 0usize;
    let mut excluded_vendor = 0usize;
    for target in targets {
        let vendor = target
            .path
            .components()
            .any(|part| vendored_component(part.as_os_str()));
        if vendor {
            excluded_vendor += 1;
            continue;
        }
        let (lines, generated) =
            source_reader.with_source(target, |reader| measure_source(reader, &mut header))?;
        if generated {
            excluded_generated += 1;
            continue;
        }
        // Count and validate every nonexcluded source before the cheap
        // rank check, even when its path will never appear in the report.
        total += 1;
        if !keep_all && !can_enter_top(&best, top, lines) {
            continue;
        }
        // Borrow the selected path when its report spelling needs no conversion.
        let path = crate::source::report_path_cow(&target.path);
        if !keep_all && !can_enter_top_path(&best, top, lines, &path) {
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
        let file = (Reverse(lines), path, test);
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

#[cfg(test)]
mod tests {
    use super::{
        MAX_REUSABLE_HEADER_BYTES, RankedFile, can_enter_top, can_enter_top_path, count_body_lines,
        generated_header, generated_marker, measure_source, vendored_component,
    };
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    use std::ffi::OsStr;
    use std::io::{Cursor, ErrorKind};

    #[test]
    fn vendor_component_matches_ascii_case_without_lossy_copy() {
        let legacy = |name: &OsStr| {
            let name = name.to_string_lossy().to_ascii_lowercase();
            name == "vendor"
                || name == "vendored"
                || name.starts_with("vendored-")
                || name.starts_with("vendored_")
        };
        for name in [
            "",
            "vendor",
            "VENDOR",
            "VeNdOrEd",
            "VENDORED-日本語",
            "Vendored_🦀",
            "vendored-",
            "vendorish",
            "vendor_src",
            "vendored.rs",
            "vendoredish",
            "vеndor", // Cyrillic е.
            "日本語",
        ] {
            let name = OsStr::new(name);
            assert_eq!(vendored_component(name), legacy(name), "{name:?}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            for bytes in [
                &b"VENDORED-\xff"[..],
                &b"vendored_\xff"[..],
                &b"vendor\xff"[..],
                &b"v\xffndored-"[..],
            ] {
                let name = OsStr::from_bytes(bytes);
                assert_eq!(vendored_component(name), legacy(name), "{name:?}");
            }
        }
    }

    #[test]
    fn top_rank_prefilter_preserves_ties_and_unfilled_heaps() {
        let mut best = BinaryHeap::<RankedFile<'_>>::new();
        assert!(!can_enter_top(&best, 0, 10));
        assert!(can_enter_top(&best, 2, 0));
        best.push((Reverse(20), "long.rs".into(), false));
        assert!(can_enter_top(&best, 2, 1));
        best.push((Reverse(10), "z.rs".into(), true));
        assert!(!can_enter_top(&best, 2, 9));
        assert!(can_enter_top(&best, 2, 10));
        assert!(can_enter_top(&best, 2, 11));
        assert!(!can_enter_top_path(&best, 2, 9, "a.rs"));
        assert!(can_enter_top_path(&best, 2, 10, "a.rs"));
        assert!(can_enter_top_path(&best, 2, 10, "z.rs"));
        assert!(!can_enter_top_path(&best, 2, 10, "zz.rs"));
        assert!(can_enter_top_path(&best, 2, 11, "zz.rs"));
        assert!(can_enter_top_path(&best, 3, 9, "zz.rs"));
        assert!(!can_enter_top_path(&BinaryHeap::new(), 0, 10, "a.rs"));
    }

    #[test]
    fn generated_marker_matches_ascii_folded_substrings_without_header_copy() {
        for source in [
            "",
            "@GENERATED",
            "prefix Do NoT EdIt",
            "日本語 AuToMaTiCaLlY GeNeRaTeD🦀",
            "not@generated_suffix",
            "@generate",
            "do not edi",
            "automatically generate",
            "do\nnot edit",
            "dо not edit", // Cyrillic о is not ASCII o.
            "日本語 @geNERated",
            "automatically GENERATED followed by text",
        ] {
            let lowered = source.to_ascii_lowercase();
            let expected = ["@generated", "do not edit", "automatically generated"]
                .iter()
                .any(|marker| lowered.contains(marker));
            assert_eq!(generated_marker(source), expected, "{source:?}");
        }

        let prefix = "x".repeat(128 * 1024);
        assert!(!generated_marker(&prefix));
        assert!(generated_marker(&format!("{prefix}Do NOT EDIT")));
    }

    #[test]
    fn generated_markers_require_leading_lexical_comments() {
        for source in [
            "/* header\nAutomatically generated\n*/\nfn f() {}",
            "/* header\r\n  DO NOT EDIT\r\n*/",
            "/* @generated */ fn f() {}",
            "/* header */ /* @generated */ fn f() {}",
            "\u{feff}/* header\n@generated\n*/",
        ] {
            assert!(generated_header(source), "{source:?}");
        }
        for source in [
            "/* header */ const X: u8 = 0; // @generated",
            "/* header */ const X: u8 = 0; /* automatically generated */",
            "const X: &str = \"/* @generated */\";",
            "const X: &str = r#\"\nAutomatically generated\n\"#;",
            "fn f() {} // do not edit",
        ] {
            assert!(!generated_header(source), "{source:?}");
        }
        let at_limit = format!("{}/* header\n@generated */", "\n".repeat(18));
        assert!(generated_header(&at_limit));
        let outside = format!("\n{at_limit}");
        assert!(!generated_header(&outside));
    }

    #[test]
    fn body_count_validates_utf8_across_chunk_boundaries() {
        for prefix in [8190, 8191, 8192] {
            for suffix in ["", "\n", "\r\n", "\na"] {
                let body = format!("{}🦀{suffix}", "x".repeat(prefix));
                let expected = body.lines().count();
                assert_eq!(
                    count_body_lines(&mut Cursor::new(body.as_bytes())).unwrap(),
                    expected
                );
            }
        }
        assert_eq!(count_body_lines(&mut Cursor::new(b"")).unwrap(), 0);
        for tail in [&[0xf0, 0x9f][..], &[0xf0, 0x9f, b'\n'][..], &[0xff][..]] {
            let mut body = vec![b'x'; 8191];
            body.extend_from_slice(tail);
            assert_eq!(
                count_body_lines(&mut Cursor::new(body)).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn header_scratch_reuses_small_capacity_and_releases_large_headers() {
        let mut header = Vec::new();
        let generated = b"// @generated\r\nfn f() {}\n";
        let measured = measure_source(&mut Cursor::new(generated), &mut header);
        assert_eq!(measured.unwrap(), (2, true));
        assert!(header.is_empty());
        let capacity = header.capacity();
        assert!(capacity >= generated.len());
        let pointer = header.as_ptr();

        for (source, expected) in [
            (&b"fn f() {}"[..], (1, false)),
            (&b""[..], (0, false)),
            (&b"// do not edit\n"[..], (1, true)),
        ] {
            let measured = measure_source(&mut Cursor::new(source), &mut header);
            assert_eq!(measured.unwrap(), expected);
            assert!(header.is_empty());
            assert_eq!(header.capacity(), capacity);
            assert_eq!(header.as_ptr(), pointer);
        }

        let large = "x".repeat(MAX_REUSABLE_HEADER_BYTES + 1);
        let measured = measure_source(&mut Cursor::new(large.as_bytes()), &mut header);
        assert_eq!(measured.unwrap(), (1, false));
        assert_eq!(header.capacity(), 0);

        let measured = measure_source(&mut Cursor::new(b"// normal\n"), &mut header);
        assert_eq!(measured.unwrap(), (1, false));
        assert!(header.is_empty());
    }

    #[test]
    fn complete_generated_header_is_required_within_byte_limit() {
        let limit = crate::source::MAX_RUST_SOURCE_BYTES as usize;
        let marker = "// @generated";
        let mut exact = format!("{}{marker}", " ".repeat(limit - marker.len()));
        let mut header = Vec::new();
        assert_eq!(
            measure_source(&mut Cursor::new(exact.as_bytes()), &mut header).unwrap(),
            (1, true)
        );
        exact.push(' ');
        let mut cursor = Cursor::new(exact.as_bytes());
        let error = measure_source(&mut cursor, &mut header).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(
            error
                .to_string()
                .contains("hotspots generated header exceeds")
        );
        assert_eq!(header.len(), limit);
        assert!(header.capacity() <= limit);
        assert_eq!(cursor.position(), limit as u64 + 1);

        // The twentieth newline completes an exact-size header. A larger
        // whole file remains admissible and its body is still validated.
        let mut twenty = "\n".repeat(19);
        twenty.push_str(&" ".repeat(limit - 20));
        twenty.push('\n');
        twenty.push_str("body\n");
        let measured = measure_source(&mut Cursor::new(twenty.as_bytes()), &mut header);
        assert_eq!(measured.unwrap(), (21, false));
        assert_eq!(header.capacity(), 0);
    }
}
