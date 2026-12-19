//! Translate spans from syn::parse_file into original UTF-8 byte ranges.

use std::ops::Range;

use proc_macro2::Span;

/// The AST must have been parsed from this exact source using parse_file.
/// Syn strips a leading BOM and the shebang text (but not its newline).
pub(crate) struct SourceMap<'a> {
    original: &'a str,
    prefix: usize,
}

impl<'a> SourceMap<'a> {
    pub(crate) fn new(original: &'a str, file: &syn::File) -> Option<Self> {
        let bom = if original.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        };
        let mut prefix = bom;
        if let Some(shebang) = &file.shebang {
            let rest = original.get(bom..)?.strip_prefix(shebang)?;
            if !rest.is_empty() && !rest.starts_with('\n') {
                return None;
            }
            prefix = prefix.checked_add(shebang.len())?;
        }
        Some(Self { original, prefix })
    }

    /// Request only when producing evidence, not for every AST node.
    /// Synthetic, missing or mismatching spans are not valid source evidence.
    pub(crate) fn range(&self, span: Span) -> Option<Range<usize>> {
        let bytes = span.byte_range();
        if bytes.is_empty() {
            return None;
        }
        let start = self.prefix.checked_add(bytes.start)?;
        let end = self.prefix.checked_add(bytes.end)?;
        let range = start..end;
        let actual = self.original.get(range.clone())?;
        let expected = span.source_text()?;
        (actual == expected.as_str()).then_some(range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::spanned::Spanned;

    #[test]
    fn maps_unicode_bom_shebang_and_crlf_to_original_bytes() {
        for prefix in [
            "",
            "\u{feff}",
            "#!/usr/bin/env rustx\r\n",
            "\u{feff}#!/usr/bin/env rustx\r\n",
        ] {
            let source =
                format!("{prefix}fn run() {{\r\n    let café = 1; let result = café;\r\n}}");
            let file = syn::parse_file(&source).unwrap();
            let map = SourceMap::new(&source, &file).unwrap();
            let syn::Item::Fn(function) = &file.items[0] else {
                panic!("function fixture");
            };
            let syn::Stmt::Local(local) = &function.block.stmts[1] else {
                panic!("local fixture");
            };
            let init = local.init.as_ref().unwrap();
            let span = init.expr.span();
            let range = map.range(span).unwrap();
            assert_eq!(range.start, source.rfind("café").unwrap());
            assert_eq!(&source[range], "café");
            let whole = map.range(function.block.span()).unwrap();
            assert_eq!(
                &source[whole],
                "{\r\n    let café = 1; let result = café;\r\n}"
            );
        }
    }

    #[test]
    fn inner_attributes_are_not_a_shebang_and_mismatched_spans_fail() {
        let source = "\u{feff}#![allow(dead_code)]\nfn run() {}";
        let file = syn::parse_file(source).unwrap();
        let map = SourceMap::new(source, &file).unwrap();
        assert!(file.shebang.is_none());
        let syn::Item::Fn(function) = &file.items[0] else {
            panic!("function fixture");
        };
        assert_eq!(
            &source[map.range(function.sig.ident.span()).unwrap()],
            "run"
        );
        let wrong = SourceMap::new("\u{feff}#![allow(dead_code)]\nfn bad() {}", &file).unwrap();
        assert_eq!(wrong.range(function.sig.ident.span()), None);
        assert_eq!(map.range(Span::call_site()), None);
    }
}
