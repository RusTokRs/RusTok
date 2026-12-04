use std::{env, io};

const DATABASE_ENV: &str = "RUSTOK_INDEX_TEST_DATABASE_URL";
const FALLBACK_ENV: &str = "DATABASE_URL";

pub(crate) fn database_url() -> io::Result<String> {
    let (variable, value) = match env::var(DATABASE_ENV) {
        Err(env::VarError::NotPresent) => (FALLBACK_ENV, env::var(FALLBACK_ENV)),
        value => (DATABASE_ENV, value),
    };

    match value {
        Ok(url) if url.starts_with("postgres://") || url.starts_with("postgresql://") => Ok(url),
        Err(env::VarError::NotPresent) => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "Set {DATABASE_ENV} or {FALLBACK_ENV} to a disposable PostgreSQL test database URL"
            ),
        )),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{variable} must contain a PostgreSQL test database URL"),
        )),
    }
}
