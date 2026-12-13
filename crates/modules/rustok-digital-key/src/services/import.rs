use std::io::{self, Cursor, Read};

use calamine::{DataRef, Reader, Xlsx, open_workbook_from_rs};
use quick_xml::{Reader as XmlReader, events::Event, name::QName};
use rust_decimal::Decimal;
use rustok_core::money::to_minor_units_exact;
use rustok_secrets::{ExposeSecret, SecretString};

use crate::{
    dto::{ImportFormat, ImportQuery, MAX_KEYS, label},
    error::DigitalKeyError,
};

pub(crate) const MAX_IMPORT_BYTES: usize = 2 * 1024 * 1024;
const MAX_KEY_BYTES: usize = 1024;
const MAX_ARCHIVE_BYTES: u128 = 8 * 1024 * 1024;

pub(super) struct Batch {
    pub query: ImportQuery,
    pub unit_cost: i64,
    pub keys: Vec<SecretString>,
}

impl Batch {
    pub fn parse(query: ImportQuery, bytes: &[u8]) -> Result<Self, DigitalKeyError> {
        if query.id.is_nil()
            || ![&query.source, &query.pool, &query.location]
                .into_iter()
                .all(|v| label(v))
            || query.currency.len() != 3
            || !query.currency.bytes().all(|byte| byte.is_ascii_uppercase())
            || query.unit_cost.len() > 32
            || bytes.len() > MAX_IMPORT_BYTES
        {
            return Err(DigitalKeyError::Invalid(
                "invalid batch metadata or file size",
            ));
        }
        let cost = Decimal::from_str_exact(&query.unit_cost).map_err(|_| invalid_cost())?;
        let unit_cost = to_minor_units_exact(cost, &query.currency).map_err(|_| invalid_cost())?;
        if !(0..=i64::MAX / MAX_KEYS as i64).contains(&unit_cost) {
            return Err(invalid_cost());
        }
        let mut keys = match query.format {
            ImportFormat::Csv => csv(bytes, &query.pool)?,
            ImportFormat::Xml => xml(bytes)?,
            ImportFormat::Xlsx => xlsx(bytes, &query.pool)?,
        };
        if keys.is_empty() {
            return Err(DigitalKeyError::Invalid("the import contains no rows"));
        }
        keys.sort_unstable_by(|a, b| a.expose_secret().cmp(b.expose_secret()));
        if keys
            .windows(2)
            .any(|p| p[0].expose_secret() == p[1].expose_secret())
        {
            return Err(DigitalKeyError::Conflict);
        }
        Ok(Self {
            query,
            unit_cost,
            keys,
        })
    }
}

fn invalid_file() -> DigitalKeyError {
    DigitalKeyError::Invalid("invalid import structure, column type, or key")
}

fn invalid_cost() -> DigitalKeyError {
    DigitalKeyError::Invalid("invalid unit cost for the selected currency")
}

fn push_key(keys: &mut Vec<SecretString>, key: &str) -> Result<(), DigitalKeyError> {
    if keys.len() >= MAX_KEYS
        || key.is_empty()
        || key.len() > MAX_KEY_BYTES
        || key.trim() != key
        || key.chars().any(char::is_control)
    {
        return Err(invalid_file());
    }
    keys.push(key.to_owned().into());
    Ok(())
}

#[derive(Clone, Copy)]
enum Columns {
    Key,
    Magento,
}

impl Columns {
    fn parse(columns: &[&str]) -> Result<Self, DigitalKeyError> {
        match columns {
            ["product_key"] => Ok(Self::Key),
            ["type", "sku", "product_key"] => Ok(Self::Magento),
            _ => Err(invalid_file()),
        }
    }

    fn key<'a>(self, columns: &[&'a str], pool: &str) -> Result<&'a str, DigitalKeyError> {
        match (self, columns) {
            (Self::Key, [key]) => Ok(key),
            (Self::Magento, [_, sku, key]) if *sku == pool => Ok(key),
            _ => Err(invalid_file()),
        }
    }
}

fn csv(bytes: &[u8], pool: &str) -> Result<Vec<SecretString>, DigitalKeyError> {
    let mut reader = csv::Reader::from_reader(bytes);
    let columns = Columns::parse(
        &reader
            .headers()
            .map_err(|_| invalid_file())?
            .iter()
            .collect::<Vec<_>>(),
    )?;
    let mut keys = Vec::new();
    for row in reader.records() {
        let row = row.map_err(|_| invalid_file())?;
        push_key(
            &mut keys,
            columns.key(&row.iter().collect::<Vec<_>>(), pool)?,
        )?;
    }
    Ok(keys)
}

fn xml(bytes: &[u8]) -> Result<Vec<SecretString>, DigitalKeyError> {
    let content = std::str::from_utf8(bytes).map_err(|_| invalid_file())?;
    let mut reader = XmlReader::from_str(content.strip_prefix('\u{feff}').unwrap_or(content));
    reader.config_mut().trim_text(true);
    let mut keys = Vec::new();
    let mut declared = false;
    let mut root_open = false;
    let mut root_closed = false;
    loop {
        match reader.read_event().map_err(|_| invalid_file())? {
            Event::Decl(_) if !declared && !root_open && !root_closed => declared = true,
            Event::Start(node)
                if !root_open
                    && !root_closed
                    && node.name() == QName(b"keys")
                    && node.attributes().next().is_none() =>
            {
                root_open = true;
            }
            Event::Start(node)
                if root_open
                    && node.name() == QName(b"key")
                    && node.attributes().next().is_none() =>
            {
                let value = reader
                    .read_text(QName(b"key"))
                    .map_err(|_| invalid_file())?;
                if value.contains(&b'<') {
                    return Err(invalid_file());
                }
                let decoded = value.decode().map_err(|_| invalid_file())?;
                let value = quick_xml::escape::unescape(&decoded).map_err(|_| invalid_file())?;
                push_key(&mut keys, &value)?;
            }
            Event::End(node) if root_open && node.name() == QName(b"keys") => {
                root_open = false;
                root_closed = true;
            }
            Event::Eof if root_closed => return Ok(keys),
            _ => return Err(invalid_file()),
        }
    }
}

fn xlsx(bytes: &[u8], pool: &str) -> Result<Vec<SecretString>, DigitalKeyError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| DigitalKeyError::Invalid("invalid Excel archive"))?;
    let expanded = archive.len();
    if expanded > 128
        || archive
            .decompressed_size()
            .is_some_and(|size| size > MAX_ARCHIVE_BYTES)
    {
        return Err(invalid_file());
    }
    let mut remaining = MAX_ARCHIVE_BYTES as u64;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|_| invalid_file())?;
        let size = io::copy(&mut entry.take(remaining + 1), &mut io::sink())
            .map_err(|_| invalid_file())?;
        remaining = remaining.checked_sub(size).ok_or_else(invalid_file)?;
    }
    let mut workbook: Xlsx<_> = open_workbook_from_rs(Cursor::new(bytes))
        .map_err(|_| DigitalKeyError::Invalid("invalid Excel workbook"))?;
    let names = workbook.sheet_names();
    let [sheet] = names.as_slice() else {
        return Err(DigitalKeyError::Invalid(
            "the Excel workbook must have one worksheet",
        ));
    };
    let mut rows = vec![vec![None; 3]; MAX_KEYS + 1];
    let mut last_row = 0;
    let mut reader = workbook
        .worksheet_cells_reader(sheet)
        .map_err(|_| DigitalKeyError::Invalid("invalid Excel worksheet"))?;
    while let Some(cell) = reader
        .next_cell_with_formula_metadata()
        .map_err(|_| invalid_file())?
    {
        if cell.formula.is_some() {
            return Err(invalid_file());
        }
        let (row, column) = cell.pos;
        let value = match cell.value {
            DataRef::Empty => continue,
            DataRef::String(s) if s.len() <= MAX_KEY_BYTES => s,
            DataRef::SharedString(s) if s.len() <= MAX_KEY_BYTES => s.to_owned(),
            DataRef::String(_) | DataRef::SharedString(_) => return Err(invalid_file()),
            _ => {
                return Err(DigitalKeyError::Invalid(
                    "Excel keys and pool cells must be text",
                ));
            }
        };
        let row = row as usize;
        let slot = rows
            .get_mut(row)
            .and_then(|line| line.get_mut(column as usize))
            .ok_or_else(invalid_file)?;
        if slot.replace(value).is_some() {
            return Err(invalid_file());
        }
        last_row = last_row.max(row);
    }
    let row_values = |row: Vec<Option<String>>| -> Vec<String> {
        let length = row
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |index| index + 1);
        row.into_iter()
            .take(length)
            .map(Option::unwrap_or_default)
            .collect()
    };
    let mut rows = rows.into_iter().take(last_row + 1).map(row_values);
    let header = rows.next().ok_or_else(invalid_file)?;
    let columns = Columns::parse(&header.iter().map(String::as_str).collect::<Vec<_>>())
        .map_err(|_| DigitalKeyError::Invalid("invalid Excel header"))?;
    let mut keys = Vec::new();
    for row in rows {
        push_key(
            &mut keys,
            columns.key(&row.iter().map(String::as_str).collect::<Vec<_>>(), pool)?,
        )?;
    }
    Ok(keys)
}
