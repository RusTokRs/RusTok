//! Spreadsheet-safe CSV encoding for explicitly projected grid fields.

use std::borrow::Cow;

fn spreadsheet_text(value: &str) -> Cow<'_, [u8]> {
    let trimmed = value
        .trim_start_matches(|character: char| character.is_whitespace() || character == '\u{feff}');
    if value.starts_with(['\t', '\r', '\n']) || trimmed.starts_with(['=', '+', '-', '@']) {
        Cow::Owned(format!("'{value}").into_bytes())
    } else {
        Cow::Borrowed(value.as_bytes())
    }
}

/// Encode an explicit header and equal-width records as UTF-8 CSV.
///
/// Every field is quoted. Strings that spreadsheet software could evaluate as
/// formulas receive a leading apostrophe, including labels in the header.
pub fn encode_csv(
    headers: &[String],
    rows: impl IntoIterator<Item = Vec<String>>,
) -> Result<Vec<u8>, csv::Error> {
    if headers.is_empty() {
        return Ok(Vec::new());
    }
    let mut writer = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .quote_style(csv::QuoteStyle::Always)
        .from_writer(Vec::new());
    writer.write_record(headers.iter().map(|value| spreadsheet_text(value)))?;
    for row in rows {
        writer.write_record(row.iter().map(|value| spreadsheet_text(value)))?;
    }
    writer
        .into_inner()
        .map_err(|error| error.into_error().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_fields_and_neutralizes_formulas() {
        let headers = ["Name".into(), "Status".into()];
        let records = [vec!["Значение, \"тест\"".into(), " =SUM(1,2)".into()]];
        let csv = encode_csv(&headers, records).expect("projected fields are valid CSV");
        assert_eq!(
            String::from_utf8(csv).expect("CSV stays UTF-8"),
            "\"Name\",\"Status\"\r\n\"Значение, \"\"тест\"\"\",\"' =SUM(1,2)\"\r\n"
        );
        assert!(encode_csv(&headers, [vec!["missing status".into()]]).is_err());
    }
}
