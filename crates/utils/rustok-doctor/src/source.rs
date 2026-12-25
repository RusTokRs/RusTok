//! Lexical views of Rust source used by the hygiene rules.

use std::borrow::Cow;

// Keep full-source lexical views and line indexes within a conservative
// admission envelope. Hotspots uses its separate streaming reader.
pub(crate) const MAX_RUST_SOURCE_BYTES: u64 = 2 * 1024 * 1024;
pub(crate) const MAX_RUST_SOURCE_LINES: usize = 65_536;

pub(crate) fn rust_input_limit(source: &str) -> Option<String> {
    let reason = if source.len() as u64 > MAX_RUST_SOURCE_BYTES {
        format!("source exceeds {MAX_RUST_SOURCE_BYTES} byte limit")
    } else if source
        .bytes()
        .filter(|&byte| byte == b'\n')
        .take(MAX_RUST_SOURCE_LINES)
        .count()
        == MAX_RUST_SOURCE_LINES
    {
        format!("source exceeds {MAX_RUST_SOURCE_LINES} line limit")
    } else {
        return None;
    };
    Some(format!(
        "Rust source skipped before lexical and AST checks: {reason}"
    ))
}

/// Use repository separators while preserving literal backslashes in Unix filenames.
pub(crate) fn report_path_cow(path: &std::path::Path) -> Cow<'_, str> {
    let name = path.to_string_lossy();
    if cfg!(windows) && name.contains('\\') {
        Cow::Owned(name.replace('\\', "/"))
    } else {
        name
    }
}

pub(crate) fn report_path(path: &std::path::Path) -> String {
    report_path_cow(path).into_owned()
}

/// Code keeps literals and masks comments. Syntax also masks literals, so delimiters in
/// a string cannot change the surrounding scope. Every mask preserves byte positions.
pub(crate) struct SourceLine<'a> {
    pub original: &'a str,
    pub start: usize,
    pub code: &'a str,
    pub syntax: &'a str,
    pub comment: &'a str,
}

/// Own each masked view once; line views borrow the original buffers.
pub(crate) struct SourceViews<'a> {
    original: &'a str,
    pub code: String,
    pub syntax: String,
    comments: String,
}

// Conservative input bounds, not a general recursion guarantee or Rust
// validity proof. Separate physical groups, recursive punctuation and
// expression tokens preserve the existing group/punctuation boundaries.
const MAX_AST_DELIMITER_DEPTH: usize = 128;
const MAX_AST_RECURSIVE_PUNCTUATION: usize = 128;
const MAX_AST_RECURSIVE_TOKENS: usize = 128;

#[derive(Clone, Copy, Default)]
struct ParseFrame {
    opening: u8,
    opaque_macro: bool,
    operators: usize,
    angles: usize,
    recursive_tokens: usize,
}

impl ParseFrame {
    fn cost(self) -> usize {
        self.operators + self.angles
    }

    fn reset(&mut self, total: &mut usize, recursive_tokens: &mut usize) {
        *total -= self.cost();
        *recursive_tokens -= self.recursive_tokens;
        self.operators = 0;
        self.angles = 0;
        self.recursive_tokens = 0;
    }
}

fn identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 128
}

// These token shapes can build recursive expressions or patterns without
// increasing physical nesting or the punctuation count. A raw identifier
// is not a keyword; compound assignment punctuation is already budgeted.
fn recursive_syntax_token(bytes: &[u8], offset: usize) -> bool {
    let keyword: &[u8] = match bytes[offset] {
        b'=' => {
            return !matches!(bytes.get(offset + 1), Some(b'=' | b'>'))
                && !matches!(
                    offset.checked_sub(1).and_then(|index| bytes.get(index)),
                    Some(
                        b'=' | b'!'
                            | b'<'
                            | b'>'
                            | b'+'
                            | b'-'
                            | b'*'
                            | b'/'
                            | b'%'
                            | b'&'
                            | b'|'
                            | b'^'
                    )
                );
        }
        b'a' => b"as",
        b'b' if bytes[offset..].starts_with(b"become") => b"become",
        b'b' if bytes[offset..].starts_with(b"box") => b"box",
        b'b' => b"break",
        b'i' => b"if",
        b'r' => b"return",
        b'y' => b"yield",
        _ => return false,
    };
    (offset == 0 || !identifier_byte(bytes[offset - 1]))
        && (offset < 2 || &bytes[offset - 2..offset] != b"r#")
        && bytes[offset..].starts_with(keyword)
        && bytes
            .get(offset + keyword.len())
            .is_none_or(|&byte| !identifier_byte(byte))
}

// A closing block immediately followed by an identifier or attribute
// starts a separate item, statement or block match arm, except for
// expression-continuing 'as' and 'else'. A following postfix/operator,
// comma or closing delimiter is deliberately not a reset boundary.
fn independent_after_brace(tail: &[u8]) -> bool {
    let Some(start) = tail.iter().position(|byte| !byte.is_ascii_whitespace()) else {
        return true;
    };
    let tail = &tail[start..];
    let first = tail[0];
    if first == b'#' {
        return true;
    }
    if !identifier_byte(first) || first.is_ascii_digit() {
        return false;
    }
    let len = tail
        .iter()
        .take_while(|&&byte| identifier_byte(byte))
        .count();
    !matches!(&tail[..len], b"as" | b"else")
}

pub(crate) enum RustParseError {
    DelimiterDepth { line: usize },
    RecursivePunctuation { line: usize },
    RecursiveTokens { line: usize },
    Syntax(syn::Error),
}

impl std::fmt::Display for RustParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DelimiterDepth { line } => write!(
                f,
                "line {line}: AST delimiter nesting exceeds safety limit {MAX_AST_DELIMITER_DEPTH}"
            ),
            Self::RecursivePunctuation { line } => write!(
                f,
                "line {line}: AST recursive punctuation exceeds safety limit {MAX_AST_RECURSIVE_PUNCTUATION}"
            ),
            Self::RecursiveTokens { line } => write!(
                f,
                "line {line}: AST recursive expression tokens exceed safety limit {MAX_AST_RECURSIVE_TOKENS}"
            ),
            Self::Syntax(error) => write!(f, "line {}: {error}", error.span().start().line),
        }
    }
}

impl SourceViews<'_> {
    /// Bound physical groups, recursive punctuation and expression tokens before handing the
    /// original source to the recursive parser. The syntax view masks
    /// comments, strings and chars. Work and stack are linear and bounded.
    pub(crate) fn parse_rust(&self) -> Result<syn::File, RustParseError> {
        self.check_ast_budget()?;
        syn::parse_file(self.original).map_err(RustParseError::Syntax)
    }

    // The compiler bridge also parses a bounded highlighted statement.
    // Reuse the same admission check before its fragment parser.
    pub(crate) fn check_ast_budget(&self) -> Result<(), RustParseError> {
        let mut frames = [ParseFrame::default(); MAX_AST_DELIMITER_DEPTH + 1];
        let mut depth = 0;
        let mut total = 0;
        let mut recursive_tokens = 0;
        let bytes = self.syntax.as_bytes();
        let line_at = |offset: usize| {
            bytes[..offset]
                .iter()
                .filter(|&&byte| byte == b'\n')
                .count()
                + 1
        };
        let mut previous = None;
        for (offset, &byte) in bytes.iter().enumerate() {
            match byte {
                b'(' | b'[' | b'{' => {
                    if depth == MAX_AST_DELIMITER_DEPTH {
                        return Err(RustParseError::DelimiterDepth {
                            line: line_at(offset),
                        });
                    }
                    // Syn retains macro arguments as token trees without
                    // parsing their flat punctuation as Rust expressions.
                    // Recognize an attached identifier! before the group;
                    // physical nesting remains bounded inside every macro.
                    let opaque_macro = frames[depth].opaque_macro
                        || previous.is_some_and(|bang: usize| {
                            bytes[bang] == b'!' && bang > 0 && identifier_byte(bytes[bang - 1])
                        });
                    depth += 1;
                    frames[depth] = ParseFrame {
                        opening: byte,
                        opaque_macro,
                        ..ParseFrame::default()
                    };
                }
                b')' | b']' | b'}' if depth > 0 => {
                    let opener = match byte {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    if frames[depth].opening == opener {
                        frames[depth].reset(&mut total, &mut recursive_tokens);
                        depth -= 1;
                        // Adjacent block statements/items do not form
                        // one recursive expression. Postfix, operators,
                        // and else/as retain the enclosing frame's cost.
                        if byte == b'}'
                            && !frames[depth].opaque_macro
                            && independent_after_brace(&bytes[offset + 1..])
                        {
                            frames[depth].reset(&mut total, &mut recursive_tokens);
                        }
                    }
                }
                _ if frames[depth].opaque_macro => {}
                b';' => frames[depth].reset(&mut total, &mut recursive_tokens),
                b',' => {
                    // Commas separate sibling operands, but may also be
                    // inside a nested generic type. Retain unmatched '<'
                    // candidates across commas rather than losing that bound.
                    total -= frames[depth].operators;
                    recursive_tokens -= frames[depth].recursive_tokens;
                    frames[depth].operators = 0;
                    frames[depth].recursive_tokens = 0;
                }
                // A flat chain of function-pointer return types recursively
                // parses its output type after every arrow. Count the arrow
                // once (at '-'); match-arm arrows remain uncharged.
                b'>' if offset > 0 && matches!(bytes[offset - 1], b'-' | b'=') => {}
                b'<' => {
                    // Angle brackets have ambiguous token roles before Rust
                    // parsing. Account conservatively without guessing types.
                    frames[depth].angles += 1;
                    total += 1;
                }
                b'>' if frames[depth].angles > 0 => {
                    frames[depth].angles -= 1;
                    total -= 1;
                }
                b'.' | b'!' | b'?' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^'
                | b'>' | b'@' => {
                    frames[depth].operators += 1;
                    total += 1;
                }
                b'=' | b'a' | b'b' | b'i' | b'r' | b'y'
                    if recursive_syntax_token(bytes, offset) =>
                {
                    frames[depth].recursive_tokens += 1;
                    recursive_tokens += 1;
                }
                _ => {}
            }
            if !byte.is_ascii_whitespace() {
                previous = Some(offset);
            }
            if total > MAX_AST_RECURSIVE_PUNCTUATION {
                return Err(RustParseError::RecursivePunctuation {
                    line: line_at(offset),
                });
            }
            if recursive_tokens > MAX_AST_RECURSIVE_TOKENS {
                return Err(RustParseError::RecursiveTokens {
                    line: line_at(offset),
                });
            }
        }
        Ok(())
    }

    pub(crate) fn lines(&self) -> Vec<SourceLine<'_>> {
        let mut start = 0;
        self.original
            .split('\n')
            .zip(self.code.split('\n'))
            .zip(self.syntax.split('\n'))
            .zip(self.comments.split('\n'))
            .map(|(((original, code), syntax), comment)| {
                let line = SourceLine {
                    original,
                    start,
                    code,
                    syntax,
                    comment,
                };
                start += original.len() + 1;
                line
            })
            .collect()
    }
}

fn mask(bytes: &mut [u8], from: usize, to: usize) {
    for byte in &mut bytes[from..to] {
        if *byte != b'\n' && *byte != b'\r' {
            *byte = b' ';
        }
    }
}

fn raw_string_start(bytes: &[u8], pos: usize) -> Option<(usize, usize)> {
    let prefix = if bytes.get(pos..pos + 2) == Some(b"br") || bytes.get(pos..pos + 2) == Some(b"cr")
    {
        2
    } else if bytes.get(pos) == Some(&b'r') {
        1
    } else {
        return None;
    };
    if pos > 0 && (bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_') {
        return None;
    }
    let mut cursor = pos + prefix;
    while bytes.get(cursor) == Some(&b'#') {
        cursor += 1;
    }
    (bytes.get(cursor) == Some(&b'"')).then_some((cursor + 1, cursor - pos - prefix))
}

fn char_literal_end(bytes: &[u8], pos: usize) -> Option<usize> {
    let mut cursor = pos + 1;
    if *bytes.get(cursor)? == b'\\' {
        cursor += 1;
        match *bytes.get(cursor)? {
            b'x' => cursor += 3,
            b'u' if bytes.get(cursor + 1) == Some(&b'{') => {
                cursor += 2;
                while bytes
                    .get(cursor)
                    .is_some_and(|byte| byte.is_ascii_hexdigit() || *byte == b'_')
                {
                    cursor += 1;
                }
                if bytes.get(cursor) != Some(&b'}') {
                    return None;
                }
                cursor += 1;
            }
            _ => cursor += 1,
        }
    } else {
        let first = *bytes.get(cursor)?;
        if first == b'\n' || first == b'\r' || first == b'\'' {
            return None;
        }
        cursor += if first < 128 {
            1
        } else if first & 0xe0 == 0xc0 {
            2
        } else if first & 0xf0 == 0xe0 {
            3
        } else {
            4
        };
    }
    (bytes.get(cursor) == Some(&b'\'')).then_some(cursor + 1)
}

// Return the end of a possibly nested block comment, or EOF if unterminated.
fn block_comment_end(bytes: &[u8], start: usize) -> usize {
    let mut cursor = start + 2;
    let mut depth = 1;
    while cursor < bytes.len() && depth > 0 {
        if bytes.get(cursor..cursor + 2) == Some(b"/*") {
            depth += 1;
            cursor += 2;
        } else if bytes.get(cursor..cursor + 2) == Some(b"*/") {
            depth -= 1;
            cursor += 2;
        } else {
            cursor += 1;
        }
    }
    cursor
}

// Rust distinguishes an inner attribute from a shebang by the first token
// after #!, ignoring whitespace and ordinary (non-documentation) comments.
fn starts_inner_attribute(mut rest: &str) -> bool {
    loop {
        rest = rest.trim_start();
        if rest.starts_with("//")
            && !rest.starts_with("//!")
            && (!rest.starts_with("///") || rest.starts_with("////"))
        {
            let Some((_, tail)) = rest.split_once('\n') else {
                return false;
            };
            rest = tail;
        } else if rest.starts_with("/*")
            && !rest.starts_with("/*!")
            && (!rest.starts_with("/**") || rest.starts_with("/***") || rest.starts_with("/**/"))
        {
            rest = &rest[block_comment_end(rest.as_bytes(), 0)..];
        } else {
            return rest.starts_with('[');
        }
    }
}

pub(crate) fn lex(source: &str) -> SourceViews<'_> {
    let mut syntax = source.as_bytes().to_vec();
    let (code, comments) = lex_code_comments(source, Some(&mut syntax));
    // INVARIANT: Only ASCII token bytes are replaced, and masked UTF-8 bytes are replaced together.
    let syntax = String::from_utf8(syntax).expect("mask preserves UTF-8");
    SourceViews {
        original: source,
        code,
        syntax,
        comments,
    }
}

// Hotspots needs leading comment text, not the literal-masked syntax
// view or indexed SourceLine records. Share the lexical recognition
// while retaining only the code and comment views.
pub(crate) fn any_leading_comment(source: &str, mut matches: impl FnMut(&str) -> bool) -> bool {
    let (code, comments) = lex_code_comments(source, None);
    code.split('\n')
        .zip(comments.split('\n'))
        .any(|(code, comment)| {
            let leading = code.len() - code.trim_start().len();
            matches(&comment[..leading])
        })
}

fn lex_code_comments(source: &str, mut syntax: Option<&mut [u8]>) -> (String, String) {
    let bytes = source.as_bytes();
    let mut code = bytes.to_vec();
    let mut mask_syntax = |from, to| {
        if let Some(syntax) = syntax.as_deref_mut() {
            mask(syntax, from, to);
        }
    };
    let mut comments: Vec<u8> = bytes
        .iter()
        .map(|byte| if *byte == b'\n' { b'\n' } else { b' ' })
        .collect();
    let mut cursor = if source.starts_with('\u{feff}') { 3 } else { 0 };
    if cursor != 0 {
        mask(&mut code, 0, cursor);
        mask_syntax(0, cursor);
    }
    // A script shebang is not Rust syntax. Inner attributes start with #![.
    if bytes.get(cursor..cursor + 2) == Some(b"#!")
        && !starts_inner_attribute(&source[cursor + 2..])
    {
        let start = cursor;
        while cursor < bytes.len() && bytes[cursor] != b'\n' {
            cursor += 1;
        }
        mask(&mut code, start, cursor);
        mask_syntax(start, cursor);
    }

    while cursor < bytes.len() {
        let start = cursor;
        if bytes.get(cursor..cursor + 2) == Some(b"//") {
            cursor += 2;
            while cursor < bytes.len() && bytes[cursor] != b'\n' {
                cursor += 1;
            }
            comments[start..cursor].copy_from_slice(&bytes[start..cursor]);
            mask(&mut code, start, cursor);
            mask_syntax(start, cursor);
        } else if bytes.get(cursor..cursor + 2) == Some(b"/*") {
            cursor = block_comment_end(bytes, start);
            comments[start..cursor].copy_from_slice(&bytes[start..cursor]);
            mask(&mut code, start, cursor);
            mask_syntax(start, cursor);
        } else if let Some((body, hashes)) = raw_string_start(bytes, cursor) {
            cursor = body;
            while cursor < bytes.len() {
                if bytes[cursor] == b'"'
                    && bytes
                        .get(cursor + 1..cursor + 1 + hashes)
                        .is_some_and(|suffix| suffix.iter().all(|byte| *byte == b'#'))
                {
                    cursor += 1 + hashes;
                    break;
                }
                cursor += 1;
            }
            mask_syntax(start, cursor);
        } else if bytes[cursor] == b'"'
            || (matches!(bytes[cursor], b'b' | b'c') && bytes.get(cursor + 1) == Some(&b'"'))
        {
            if bytes[cursor] != b'"' {
                cursor += 1;
            }
            cursor += 1;
            while cursor < bytes.len() {
                if bytes[cursor] == b'\\' {
                    cursor = (cursor + 2).min(bytes.len());
                } else if bytes[cursor] == b'"' {
                    cursor += 1;
                    break;
                } else {
                    cursor += 1;
                }
            }
            mask_syntax(start, cursor);
        } else if bytes[cursor] == b'\''
            || (bytes[cursor] == b'b' && bytes.get(cursor + 1) == Some(&b'\''))
        {
            let quote = cursor + usize::from(bytes[cursor] == b'b');
            if let Some(end) = char_literal_end(bytes, quote) {
                cursor = end;
                mask_syntax(start, cursor);
            } else {
                cursor += 1;
            }
        } else {
            cursor += 1;
        }
    }

    // INVARIANT: Only ASCII token bytes are replaced, and masked UTF-8 bytes are replaced together.
    let code = String::from_utf8(code).expect("mask preserves UTF-8");
    // INVARIANT: Masking preserves valid UTF-8 comment byte boundaries.
    let comments = String::from_utf8(comments).expect("comments preserve UTF-8");
    (code, comments)
}

#[cfg(test)]
mod tests {
    use super::{MAX_AST_DELIMITER_DEPTH, MAX_AST_RECURSIVE_PUNCTUATION, RustParseError, lex};

    #[test]
    fn report_path_cow_borrows_and_preserves_platform_separators() {
        use super::{report_path, report_path_cow};
        use std::borrow::Cow;
        use std::path::Path;

        let path = Path::new("src/日本語.rs");
        let value = report_path_cow(path);
        assert!(matches!(value, Cow::Borrowed(_)));
        assert_eq!(value, report_path(path));

        let literal = Path::new(r"src\file.rs");
        let value = report_path_cow(literal);
        if cfg!(windows) {
            assert_eq!(value, "src/file.rs");
            assert!(matches!(value, Cow::Owned(_)));
        } else {
            assert_eq!(value, r"src\file.rs");
            assert!(matches!(value, Cow::Borrowed(_)));
        }

        #[cfg(unix)]
        {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;
            let invalid = Path::new(OsStr::from_bytes(b"src/\xff.rs"));
            let value = report_path_cow(invalid);
            assert_eq!(value, "src/\u{fffd}.rs");
            assert!(matches!(value, Cow::Owned(_)));
        }
    }

    #[test]
    fn leading_comment_views_match_full_lexical_views() {
        for source in [
            "",
            "\u{feff}#!/bin/rust\r\n// @generated\r\n",
            "#! /* ordinary */ [cfg(test)]\n/* 🦀 /* nested */ continuation\n @generated */",
            "/* leading */ let x = r#\"// not a comment\"#; // trailing\r\n",
            "let x = '🦀';\n  /* leading */ fn f() {}\n",
            "/* unterminated\n continued",
        ] {
            let full = lex(source);
            let expected: Vec<_> = full
                .lines()
                .into_iter()
                .map(|line| {
                    let leading = line.code.len() - line.code.trim_start().len();
                    &line.comment[..leading]
                })
                .collect();
            let mut actual = Vec::new();
            assert!(!super::any_leading_comment(source, |comment| {
                actual.push(comment.to_owned());
                false
            }));
            assert_eq!(actual, expected, "{source:?}");
            assert_eq!(
                super::any_leading_comment(source, |comment| comment.contains("@generated")),
                expected
                    .iter()
                    .any(|comment| comment.contains("@generated"))
            );
        }
    }

    #[test]
    fn rust_source_admission_checks_size_and_line_boundary() {
        use super::{MAX_RUST_SOURCE_BYTES, MAX_RUST_SOURCE_LINES, rust_input_limit};
        let size = "x".repeat(MAX_RUST_SOURCE_BYTES as usize);
        assert!(rust_input_limit(&size).is_none());
        assert!(
            rust_input_limit(&(size + "x"))
                .unwrap()
                .contains("byte limit")
        );
        let lines = "\n".repeat(MAX_RUST_SOURCE_LINES - 1);
        assert!(rust_input_limit(&lines).is_none());
        assert!(
            rust_input_limit(&(lines + "\n"))
                .unwrap()
                .contains("line limit")
        );
    }

    #[test]
    fn ast_delimiter_limit_counts_only_unmasked_matching_delimiters() {
        let nested = |count: usize| format!("{}0{}", "(".repeat(count), ")".repeat(count));
        // The function body contributes one delimiter.
        let at_limit = format!(
            "fn f() {{ let _ = {}; }}",
            nested(MAX_AST_DELIMITER_DEPTH - 1)
        );
        assert!(lex(&at_limit).parse_rust().is_ok());
        let deep = format!(
            "fn f() {{\r\n    let _ = {};\r\n}}",
            nested(MAX_AST_DELIMITER_DEPTH)
        );
        assert!(matches!(
            lex(&deep).parse_rust(),
            Err(RustParseError::DelimiterDepth { line: 2 })
        ));
        let masked = format!(
            "fn f() {{ let _ = r#\"{}\"#; let _ = '{{'; /* {} */ // {}\n }}",
            "(".repeat(1024),
            "[".repeat(1024),
            "{".repeat(1024),
        );
        assert!(lex(&masked).parse_rust().is_ok());
        let unmatched = "fn f( {";
        assert!(matches!(
            lex(unmatched).parse_rust(),
            Err(RustParseError::Syntax(_))
        ));
    }

    #[test]
    fn ast_recursive_expression_tokens_bound_keyword_and_assignment_chains() {
        use super::MAX_AST_RECURSIVE_TOKENS;
        let at_limit = format!(
            "fn f() {{ {}0; }}",
            "return ".repeat(MAX_AST_RECURSIVE_TOKENS)
        );
        assert!(lex(&at_limit).parse_rust().is_ok());
        let assignments = format!("fn f() {{ {}0; }}", "a = ".repeat(MAX_AST_RECURSIVE_TOKENS));
        assert!(lex(&assignments).parse_rust().is_ok());
        let cases = [
            format!("fn f() {{ {}0; }}", "return ".repeat(129)),
            format!("fn f() {{ loop {{ {}0; }} }}", "break ".repeat(512)),
            format!("fn f() {{ {}0; }}", "yield ".repeat(1024)),
            format!("fn f() {{ {}0; }}", "a = ".repeat(1024)),
            format!("fn f() {{ let _ = 0{}; }}", " as u32".repeat(8192)),
            format!(
                "fn f() {{ if true {{}} {}else {{}} }}",
                "else if true {} ".repeat(8192)
            ),
            format!(
                "fn f() {{ {}true{}; }}",
                "if ".repeat(1024),
                " {} else { false }".repeat(1024)
            ),
        ];
        for source in cases {
            assert!(matches!(
                lex(&source).parse_rust(),
                Err(RustParseError::RecursiveTokens { line: 1 })
            ));
        }
        // Semicolons, sibling arguments, and independent braces separate
        // chains. Keyword spellings in raw identifiers, comments, strings,
        // and opaque macro token trees do not contribute recursive work.
        let controls = format!(
            "fn f() {{ {} call({}); opaque! {{ {} }}; let _ = \"{}\"; /* {} */ }}",
            "if ready { return; } x = 0;".repeat(256),
            "return 0,".repeat(256),
            "if return break yield as a = ".repeat(256),
            "if return break yield as a = ".repeat(256),
            "if return break yield as a = ".repeat(256),
        );
        assert!(lex(&controls).parse_rust().is_ok());
        let identifiers = format!(
            "fn f() {{ call({}); }}",
            "r#if,returning,breakfast,yielded,asymmetry,".repeat(256)
        );
        assert!(lex(&identifiers).parse_rust().is_ok());
        let arms = format!("fn f() {{ match x {{ {} }} }}", "0 => 0,".repeat(256));
        assert!(lex(&arms).parse_rust().is_ok());
        let nested = format!(
            "fn f() {{ {}( {}0); }}",
            "return ".repeat(65),
            "return ".repeat(64)
        );
        assert!(matches!(
            lex(&nested).parse_rust(),
            Err(RustParseError::RecursiveTokens { .. })
        ));
    }

    #[test]
    fn ast_budget_bounds_flat_return_types_and_recursive_patterns() {
        use super::MAX_AST_RECURSIVE_TOKENS;
        let arrow = |count| format!("type Deep = {}u8;", "fn() -> ".repeat(count));
        let binding = |count| {
            let nested = (0..count)
                .map(|index| format!("binding_{index} @ "))
                .collect::<String>();
            format!("fn inspect(x: u8) {{ match x {{ {nested}_ => (), }} }}")
        };
        let boxed = |count| {
            format!(
                "fn inspect(x: u8) {{ match x {{ {}_ => (), }} }}",
                "box ".repeat(count)
            )
        };
        let tail = |count| format!("fn f() {{ {}0; }}", "become ".repeat(count));
        for source in [
            arrow(MAX_AST_RECURSIVE_PUNCTUATION),
            binding(MAX_AST_RECURSIVE_PUNCTUATION),
            boxed(MAX_AST_RECURSIVE_TOKENS),
            tail(MAX_AST_RECURSIVE_TOKENS),
        ] {
            assert!(lex(&source).parse_rust().is_ok());
        }
        for source in [arrow(129), binding(129)] {
            assert!(matches!(
                lex(&source).parse_rust(),
                Err(RustParseError::RecursivePunctuation { line: 1 })
            ));
        }
        for source in [boxed(129), tail(129)] {
            assert!(matches!(
                lex(&source).parse_rust(),
                Err(RustParseError::RecursiveTokens { line: 1 })
            ));
        }

        let siblings = format!(
            "fn inspect(x: u8) {{ match x {{ {} }} }}",
            "binding @ 0 => (),".repeat(256)
        );
        assert!(lex(&siblings).parse_rust().is_ok());
        let callbacks = format!("type Callbacks = ({});", "fn() -> u8,".repeat(256));
        assert!(lex(&callbacks).parse_rust().is_ok());
        let masked = format!(
            "fn f() {{ opaque! {{ {} }}; call({}); let _ = \"{}\"; }}",
            "fn() -> a @ box become ".repeat(256),
            "r#box,r#become,boxcar,becoming,".repeat(256),
            "fn() -> a @ box become ".repeat(256),
        );
        assert!(lex(&masked).parse_rust().is_ok());
    }

    #[test]
    fn ast_recursive_punctuation_bounds_flat_chains_and_angle_paths() {
        let cases = [
            format!(
                "type Deep = {}u8{};",
                "Option<".repeat(256),
                ">".repeat(256)
            ),
            format!(
                "type Deep = {}u8{};",
                "Result<u8, ".repeat(256),
                ">".repeat(256)
            ),
            format!(
                "fn f() {{ let _ = 0_u64{}; }}",
                ".wrapping_add(1)".repeat(512)
            ),
            format!("fn f() {{ let _ = {}true; }}", "!".repeat(2048)),
            format!("fn f() {{ let _ = {}true; }}", "true && ".repeat(8192)),
        ];
        for source in cases {
            assert!(matches!(
                lex(&source).parse_rust(),
                Err(RustParseError::RecursivePunctuation { line: 1 })
            ));
        }
        let at_limit = format!(
            "type Deep = {}u8{};",
            "Option<".repeat(MAX_AST_RECURSIVE_PUNCTUATION),
            ">".repeat(MAX_AST_RECURSIVE_PUNCTUATION)
        );
        assert!(lex(&at_limit).parse_rust().is_ok());
        let over_limit = at_limit.replacen("u8", "Option<u8>", 1);
        assert!(matches!(
            lex(&over_limit).parse_rust(),
            Err(RustParseError::RecursivePunctuation { line: 1 })
        ));
        // Independent statements and sibling array elements must not
        // accumulate an artificial chain over the whole file.
        let independent = format!(
            "fn f() {{ {} let _ = [{}]; }}",
            "let _ = 1 < 2; let _ = 0_u64.wrapping_add(1);".repeat(512),
            "true && true,".repeat(1024),
        );
        assert!(lex(&independent).parse_rust().is_ok());
        let methods = format!(
            "struct Owner; impl Owner {{ {} }}",
            (0..192)
                .map(|index| format!("fn f{index}(&self) -> Option<u8> {{ Some(0) }}"))
                .collect::<String>()
        );
        assert!(lex(&methods).parse_rust().is_ok());
        // Long independent condition blocks and opaque view-like macro
        // token trees are real controls from the owner corpus. Neither
        // consumes a cumulative expression chain.
        let guards = format!(
            "fn f() {{ {} }}",
            "if a.ready() && b.ready() { return; }".repeat(128)
        );
        assert!(lex(&guards).parse_rust().is_ok());
        let view = format!(
            "fn f() {{ view! {{ {} }}; }}",
            "<Field value=move || model.get() />".repeat(128)
        );
        assert!(lex(&view).parse_rust().is_ok());
        let deep_macro = format!(
            "fn f() {{ opaque! {{ {}0{} }}; }}",
            "{".repeat(128),
            "}".repeat(128)
        );
        assert!(matches!(
            lex(&deep_macro).parse_rust(),
            Err(RustParseError::DelimiterDepth { .. })
        ));
        let chain = format!(
            "fn f() {{ let _ = {{0_u64}}{}; }}",
            ".wrapping_add(1)".repeat(512)
        );
        assert!(matches!(
            lex(&chain).parse_rust(),
            Err(RustParseError::RecursivePunctuation { .. })
        ));
        let masked = format!(
            "fn f() {{ let _ = r#\"{}\"#; /* {} */ }}",
            ".?!<".repeat(512),
            "!<".repeat(512)
        );
        assert!(lex(&masked).parse_rust().is_ok());
    }

    #[test]
    fn views_preserve_byte_offsets_and_real_comments() {
        let source = "\u{feff}#!/bin/panic!(script)\r\n\
            let текст = r##\"// SAFETY: fake /* 🦀 */\"##;\r\n\
            /* outer /* nested */ SAFETY: real */ let c = '🦀';\r\n\
            let invalid = '\\u{bad';\r\n\
            panic!(\"real\");\r\n";
        let buffers = lex(source);
        let views = buffers.lines();
        assert_eq!(buffers.code.len(), source.len());
        assert_eq!(buffers.syntax.len(), source.len());
        for line in &views {
            let range = line.start..line.start + line.original.len();
            assert_eq!(&source[range.clone()], line.original);
            assert_eq!(&buffers.code[range.clone()], line.code);
            assert_eq!(&buffers.syntax[range], line.syntax);
            assert_eq!(line.original.len(), line.code.len());
            assert_eq!(line.original.len(), line.syntax.len());
            assert_eq!(line.original.len(), line.comment.len());
        }
        assert!(views[0].syntax.trim().is_empty());
        assert!(!views[1].comment.contains("SAFETY:"));
        assert!(views[2].comment.contains("SAFETY: real"));
        assert!(!views[2].syntax.contains('🦀'));
        assert!(views[4].syntax.contains("panic!"));
    }

    #[test]
    fn syntax_masks_complete_literals_without_hiding_lifetimes_or_labels() {
        let source = r####"fn sample<'a>(value: &'a str) {
    'outer: loop {
        let _ = (b"}", c"// not a comment", b'{', '🦀', '\u{1f980}');
        let _ = (br##"// { "# }"##, cr#"/* text */"#, r#"// panic!()"#);
        break 'outer;
    }
    // real comment
}"####;
        let views = lex(source);
        let lines = views.lines();
        assert_eq!(views.syntax.len(), source.len());
        assert_eq!(views.code.len(), source.len());
        assert_eq!(lines[0].syntax, lines[0].original);
        assert_eq!(lines[1].syntax, lines[1].original);
        assert_eq!(lines[4].syntax, lines[4].original);
        for line in &lines[2..4] {
            for (original, masked) in line.original.bytes().zip(line.syntax.bytes()) {
                if original == b' ' {
                    assert_eq!(masked, b' ');
                }
            }
            assert!(line.comment.trim().is_empty());
            assert!(line.syntax.trim_start().starts_with("let _ = ("));
            assert!(
                line.syntax
                    .bytes()
                    .all(|byte| b" let_=(),;".contains(&byte))
            );
            assert_eq!(line.code, line.original);
        }
        assert!(lines[6].comment.contains("real comment"));
    }

    #[test]
    fn inner_attributes_ignore_ordinary_comments_after_hash_bang() {
        for attribute in [
            "#! /* nested /* 🦀 */ comment */ [cfg(test)]",
            "#! // ordinary comment\n[cfg(test)]",
            "#! /**/ [cfg(test)]",
            "#! /*** ordinary */ [cfg(test)]",
        ] {
            let source = format!("{attribute}\nfn test() {{}}\n");
            let views = lex(&source);
            assert!(views.syntax.starts_with("#!"), "{attribute}");
            assert!(views.syntax.contains("[cfg(test)]"), "{attribute}");
            assert_eq!(views.syntax.len(), source.len());
        }
        for source in [
            "#!/bin/rust\nfn run() {}",
            "#! /// doc [cfg(test)]\nfn run() {}",
            "#! /*! doc */ [cfg(test)]\nfn run() {}",
        ] {
            let views = lex(source);
            assert!(views.lines()[0].syntax.trim().is_empty(), "{source}");
        }
    }

    #[test]
    fn inner_attribute_is_not_a_shebang() {
        for attribute in ["#![cfg(test)]", "#! [cfg(test)]"] {
            let source = format!("{attribute}\nfn test() {{}}\n");
            let buffers = lex(&source);
            let views = buffers.lines();
            assert_eq!(views[0].syntax, attribute);
        }
    }
}
