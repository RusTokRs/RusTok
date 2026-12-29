"""Build a disposable, single-tenant Product read fixture for the SQLite probe."""
import argparse
import shutil
import sqlite3
import time
from pathlib import Path


def index_publication_days(db, rows):
    """Materialize the Product summary for this immutable, unrestricted SQLite fixture."""
    started = time.monotonic()
    with db:
        db.execute("BEGIN IMMEDIATE")
        db.execute("""
            CREATE TABLE product_publication_days (
                tenant_id BLOB NOT NULL, channel TEXT NOT NULL,
                span_seconds INTEGER NOT NULL, day_start INTEGER NOT NULL, items INTEGER NOT NULL CHECK(items > 0),
                PRIMARY KEY (tenant_id, channel, span_seconds, day_start)
            ) WITHOUT ROWID
        """)
        # Group bounded ranges to avoid a 100M-row temporary sort.
        for start in range(1, rows + 1, 100_000):
            db.execute("""
                INSERT INTO product_publication_days
                SELECT tenant_id, '', 3600, published_at / 3600 * 3600, count(*)
                FROM products
                WHERE id BETWEEN unhex(printf('%032x',?)) AND unhex(printf('%032x',?))
                  AND status='active' AND published_at >= 0 AND metadata='{}'
                GROUP BY tenant_id, published_at / 3600
                ON CONFLICT (tenant_id, channel, span_seconds, day_start)
                DO UPDATE SET items = items + excluded.items
            """, (start, min(rows, start + 99_999)))
        db.execute("""
            INSERT INTO product_publication_days
            SELECT tenant_id, channel, 86400, day_start / 86400 * 86400, sum(items)
            FROM product_publication_days WHERE span_seconds = 3600
            GROUP BY tenant_id, channel, day_start / 86400
        """)
        count, days = db.execute(
            "SELECT sum(items), count(*) FROM product_publication_days WHERE span_seconds = 86400"
        ).fetchone()
        if count != rows:
            raise RuntimeError("Incomplete publication summary")
        for op in ("INSERT", "UPDATE", "DELETE"):
            db.execute(f"""CREATE TRIGGER freeze_products_{op} BEFORE {op} ON products
                          BEGIN SELECT RAISE(ABORT, 'immutable catalog fixture'); END""")
    print(f"publication_days={days} rows={count} build_s={time.monotonic()-started:.2f}", flush=True)


def seed(path, rows, *, cross_midnight=False):
    origin = 1_600_000_000
    if cross_midnight:
        # Put 33 of the middle page’s 48 products on or after midnight.
        midpoint_id = rows - ((rows - 1) // 96) * 48
        origin -= (origin + midpoint_id - 32) % 86400
    started = time.monotonic()
    path.touch(exist_ok=False)
    db = sqlite3.connect(path)
    try:
        db.executescript("""
            PRAGMA page_size=16384;
            PRAGMA cache_size=-65536;
            CREATE TABLE products (
                id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, status TEXT NOT NULL,
                seller_id TEXT, vendor TEXT, product_type TEXT, shipping_profile_slug TEXT,
                primary_category_id BLOB, metadata TEXT NOT NULL, created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL, published_at INTEGER NOT NULL,
                revision INTEGER NOT NULL
            ) WITHOUT ROWID;
            CREATE INDEX benchmark_publication_order ON products(published_at, created_at, id);
        """)
        for start in range(1, rows + 1, 100_000):
            if shutil.disk_usage(path.parent).free < 5 * 1024**3:
                raise RuntimeError("Less than 5 GiB free, stopping fixture creation")
            end = min(rows, start + 99_999)
            with db:
                db.execute("""
                    WITH RECURSIVE series(i) AS (
                        SELECT ? UNION ALL SELECT i + 1 FROM series WHERE i < ?
                    )
                    INSERT INTO products(id, tenant_id, status, metadata, created_at,
                                         updated_at, published_at, revision)
                    SELECT unhex(printf('%032x',i)), unhex('00000000000000000000000000000001'),
                           'active','{}',?3+i,?3+i,?3+i,1
                    FROM series
                """, (start, end, origin))
            if db.total_changes != end:
                raise RuntimeError(f"Expected {end} inserts, got {db.total_changes}")
            if end % 5_000_000 == 0 or end == rows:
                print(f"rows={end} bytes={path.stat().st_size} elapsed_s={time.monotonic()-started:.2f}", flush=True)
        db.execute("PRAGMA optimize")
        index_publication_days(db, rows)
    finally:
        db.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    parser.add_argument("--rows", type=int, choices=[1000, 1_000_000, 100_000_000], required=True)
    parser.add_argument("--cross-midnight", action="store_true",
                        help="Align the middle page across a UTC day boundary")
    args = parser.parse_args()
    seed(args.path, args.rows, cross_midnight=args.cross_midnight)
