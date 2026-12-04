//! A set of helper functions for unescaping Fluent unicode escape sequences.
//!
//! # Unicode
//!
//! Fluent supports UTF-8 in all FTL resources, but it also allows
//! unicode sequences to be escaped in [`String
//! Literals`](super::ast::InlineExpression::StringLiteral).
//!
//! Four byte sequences are encoded with `\u` and six byte
//! sequences using `\U`.
//! ## Example
//!
//! ```
//! use fluent_syntax::unicode::unescape_unicode_to_string;
//!
//! assert_eq!(
//!     unescape_unicode_to_string("Foo \\u5bd2 Bar"),
//!     "Foo 寒 Bar"
//! );
//!
//! assert_eq!(
//!     unescape_unicode_to_string("Foo \\U01F68A Bar"),
//!     "Foo 🚊 Bar"
//! );
//! ```
//!
//! # Other unescapes
//!
//! This also allows for a char `"` to be present inside an FTL string literal,
//! and for `\` itself to be escaped.
//!
//! ## Example
//!
//! ```
//! use fluent_syntax::unicode::unescape_unicode_to_string;
//!
//! assert_eq!(
//!     unescape_unicode_to_string("Foo \\\" Bar"),
//!     "Foo \" Bar"
//! );
//! assert_eq!(
//!     unescape_unicode_to_string("Foo \\\\ Bar"),
//!     "Foo \\ Bar"
//! );
//! ```
use std::borrow::Cow;
use std::char;
use std::fmt;

const UNKNOWN_CHAR: char = '�';

fn encode_unicode(s: Option<&str>) -> char {
    s.and_then(|s| u32::from_str_radix(s, 16).ok().and_then(char::from_u32))
        .unwrap_or(UNKNOWN_CHAR)
}

/// Unescapes to a writer without allocating.
/// Malformed escapes yield U+FFFD; incomplete hexadecimal escapes leave the
/// first non-hexadecimal character unconsumed.
///
/// ## Example
///
/// ```
/// use fluent_syntax::unicode::unescape_unicode;
///
/// let mut s = String::new();
/// unescape_unicode(&mut s, "Foo \\U01F60A Bar");
/// assert_eq!(s, "Foo 😊 Bar");
/// ```
pub fn unescape_unicode<W>(w: &mut W, input: &str) -> fmt::Result
where
    W: fmt::Write,
{
    if unescape(w, input)? {
        return Ok(());
    }
    w.write_str(input)
}

fn unescape<W>(w: &mut W, input: &str) -> Result<bool, std::fmt::Error>
where
    W: fmt::Write,
{
    let mut rest = input;
    let mut escaped = false;
    while let Some(slash) = rest.find('\\') {
        escaped = true;
        w.write_str(&rest[..slash])?;
        rest = &rest[slash + 1..];

        let Some(kind) = rest.chars().next() else {
            // A standalone trailing backslash is malformed, but this public
            // helper can also be called on strings not produced by the parser.
            w.write_char(UNKNOWN_CHAR)?;
            break;
        };
        rest = &rest[kind.len_utf8()..];

        let decoded = match kind {
            '\\' | '"' | '{' => kind,
            'u' | 'U' => {
                let width = if kind == 'u' { 4 } else { 6 };
                // Consume only ASCII hex digits. A malformed escape cannot
                // split a UTF-8 scalar or swallow unrelated following text.
                let digits = rest
                    .bytes()
                    .take(width)
                    .take_while(|byte| byte.is_ascii_hexdigit())
                    .count();
                let decoded = if digits == width {
                    encode_unicode(Some(&rest[..digits]))
                } else {
                    UNKNOWN_CHAR
                };
                rest = &rest[digits..];
                decoded
            }
            _ => UNKNOWN_CHAR,
        };
        w.write_char(decoded)?;
    }
    if escaped {
        w.write_str(rest)?;
    }
    Ok(escaped)
}

/// Unescapes to a `Cow<str>` optionally allocating, with the same malformed
/// escape behavior as [`unescape_unicode`].
///
/// ## Example
///
/// ```
/// use fluent_syntax::unicode::unescape_unicode_to_string;
///
/// assert_eq!(
///     unescape_unicode_to_string("Foo \\U01F60A Bar"),
///     "Foo 😊 Bar"
/// );
/// ```
pub fn unescape_unicode_to_string(input: &str) -> Cow<'_, str> {
    let mut result = String::new();
    let owned = unescape(&mut result, input).expect("String write methods don't Err");
    if owned {
        Cow::Owned(result)
    } else {
        Cow::Borrowed(input)
    }
}
