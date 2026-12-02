use crate::{Error, Result};
use sea_orm::{
    DbBackend, DbErr,
    sea_query::{Alias, Condition, Expr, ExprTrait, Func, IntoColumnRef},
};

/// A bounded text filter for live owner tables. The caller retains authority
/// over the selected rows, transaction and pagination.
#[derive(Debug)]
pub struct TableSearch<'a>(&'a str);

impl<'a> TableSearch<'a> {
    pub fn from_input(input: Option<&'a str>, max_chars: usize) -> Result<Option<Self>> {
        let Some(term) = input.map(str::trim).filter(|term| !term.is_empty()) else {
            return Ok(None);
        };
        if term.contains('\0') || term.chars().count() > max_chars {
            return Err(Error::Validation("invalid table search text".into()));
        }
        Ok(Some(Self(term)))
    }

    /// Matches a literal substring on both profiles and the platform's
    /// full-text query on PostgreSQL. SQL identifiers come from the owner
    /// schema and the search input is bound as a value in both branches.
    pub fn condition(
        &self,
        backend: DbBackend,
        column: impl IntoColumnRef,
    ) -> std::result::Result<Condition, DbErr> {
        let column = Expr::col(column);
        let function = match backend {
            DbBackend::Postgres => "strpos",
            DbBackend::Sqlite => "instr",
            _ => return Err(DbErr::Custom("unsupported backend for table search".into())),
        };
        let substring = Expr::expr(
            Func::cust(Alias::new(function))
                .arg(column.clone())
                .arg(Expr::value(self.0)),
        )
        .gt(0);
        let predicate = Condition::any().add(substring);
        if backend == DbBackend::Postgres {
            let query = postgres_web_query(2);
            Ok(predicate.add(Expr::cust_with_exprs(
                format!("to_tsvector('simple', $1) @@ {query}"),
                [column, Expr::value(self.0)],
            )))
        } else {
            Ok(predicate)
        }
    }
}

/// The platform's PostgreSQL web query over a bound value at a one-based parameter position.
pub fn postgres_web_query(parameter: u16) -> String {
    format!("websearch_to_tsquery('simple', ${parameter})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{
        ConnectionTrait, Database, DatabaseTransaction, TransactionTrait, sea_query::Query,
    };

    #[test]
    fn input_is_trimmed_and_bounded_by_characters() {
        assert!(TableSearch::from_input(None, 3).unwrap().is_none());
        assert!(TableSearch::from_input(Some(" \t "), 3).unwrap().is_none());
        assert_eq!(
            TableSearch::from_input(Some(" ёжик "), 4)
                .unwrap()
                .unwrap()
                .0,
            "ёжик"
        );
        assert!(TableSearch::from_input(Some("ёжик"), 3).is_err());
        assert!(TableSearch::from_input(Some("a\0b"), 3).is_err());
    }

    #[tokio::test]
    async fn sqlite_matches_literal_punctuation_and_cyrillic() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        seed(&tx).await;
        assert_eq!(find(&tx, "%").await, [1]);
        assert_eq!(find(&tx, "поиск").await, [2]);
        assert!(find(&tx, "search archive").await.is_empty());
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires an isolated RUSTOK_SEARCH_TEST_DATABASE_URL"]
    async fn postgres_uses_platform_full_text_and_preserves_literal_punctuation() {
        let url = std::env::var("RUSTOK_SEARCH_TEST_DATABASE_URL").unwrap();
        let db = Database::connect(&url).await.unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let tx = db.begin().await.unwrap();
        seed(&tx).await;
        assert_eq!(find(&tx, "%").await, [1]);
        assert_eq!(find(&tx, "поиск").await, [2]);
        assert_eq!(find(&tx, "search archive").await, [3]);
        assert_eq!(find(&tx, r#"quote "mark""#).await, [4]);
        tx.rollback().await.unwrap();
    }

    async fn seed(tx: &DatabaseTransaction) {
        tx.execute_unprepared("CREATE TEMP TABLE table_search_titles (id int, title text)")
            .await
            .unwrap();
        tx.execute_unprepared(
            r#"INSERT INTO table_search_titles VALUES
                (1, '100% literal'), (2, 'русский поиск'),
                (3, 'search project archive'), (4, 'quote "mark"')"#,
        )
        .await
        .unwrap();
    }

    async fn find(tx: &DatabaseTransaction, value: &str) -> Vec<i32> {
        let backend = tx.get_database_backend();
        let id = Alias::new("id");
        let query = Query::select()
            .column(id.clone())
            .from(Alias::new("table_search_titles"))
            .cond_where(
                TableSearch::from_input(Some(value), 200)
                    .unwrap()
                    .unwrap()
                    .condition(backend, Alias::new("title"))
                    .unwrap(),
            )
            .order_by(id, sea_orm::sea_query::Order::Asc)
            .to_owned();
        tx.query_all_raw(backend.build(&query))
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.try_get("", "id").unwrap())
            .collect()
    }
}
