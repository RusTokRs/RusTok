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


def populate_cards(db, rows):
    """Synthetic read data. Offers model size, colour, price and stock, not owner tables."""
    db.executescript("""
        CREATE TABLE product_translations (
            id BLOB PRIMARY KEY, product_id BLOB UNIQUE, tenant_id BLOB, locale TEXT,
            title TEXT, handle TEXT, description TEXT, meta_title TEXT, meta_description TEXT
        ) WITHOUT ROWID;
        CREATE TABLE product_images (
            id BLOB PRIMARY KEY, product_id BLOB, media_id BLOB, position INTEGER
        ) WITHOUT ROWID;
        CREATE INDEX fixture_images ON product_images(product_id, position, id);
        CREATE TABLE product_image_translations (
            id BLOB PRIMARY KEY, image_id BLOB UNIQUE, locale TEXT, alt_text TEXT
        ) WITHOUT ROWID;
        CREATE TABLE fixture_offers (
            product_id BLOB, sku INTEGER UNIQUE, color TEXT, size TEXT,
            price_cents INTEGER NOT NULL, stock INTEGER NOT NULL,
            PRIMARY KEY(product_id, color, size)
        ) WITHOUT ROWID;
    """)
    for start in range(1, rows + 1, 10000):
        if shutil.disk_usage(Path(db.execute("PRAGMA database_list").fetchone()[2]).parent).free < 5 * 1024**3:
            raise RuntimeError("Less than 5 GiB free, stopping fixture creation")
        with db:
            db.execute("CREATE TEMP TABLE batch AS WITH RECURSIVE seq(i) AS (SELECT ? UNION ALL SELECT i+1 FROM seq WHERE i<?) SELECT i, unhex(printf('%032x',i)) AS id FROM seq",
                       (start, min(rows, start+9999)))
            db.execute("""INSERT INTO product_translations
                SELECT b.id,b.id,p.tenant_id,'en','Shirt '||i,'shirt-'||i,'Cotton shirt '||i,NULL,NULL
                FROM batch b JOIN products p ON p.id=b.id""")
            db.execute("""INSERT INTO product_images
                SELECT unhex(printf('%032x',2*i+k)), id, unhex(printf('%032x',2*i+k)), k
                FROM batch CROSS JOIN (SELECT 0 k UNION ALL SELECT 1)""")
            db.execute("""INSERT INTO product_image_translations
                SELECT unhex(printf('%032x',2*i)),unhex(printf('%032x',2*i)),'en','Front '||i FROM batch""")
            db.execute("""INSERT INTO fixture_offers
                SELECT id, 4*i+k, CASE WHEN k<2 THEN 'blue' ELSE 'red' END,
                       CASE WHEN k%2=0 THEN 'M' ELSE 'L' END,
                       1000+i%9000+100*k,(i+k)%21
                FROM batch CROSS JOIN (SELECT 0 k UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3)""")
            db.execute("DROP TABLE batch")


def seed(path, rows, *, cross_midnight=False, cards=False):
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
        if cards:
            populate_cards(db, rows)
    finally:
        db.close()


def verify_details(db, rows):
    counts = {
        "products": 1, "product_translations": 1, "product_images": 2,
        "product_image_translations": 1, "fixture_offers": 4,
        "product_variants": 4, "product_variant_axes": 2,
        "product_variant_axis_values": 4,
        "product_variant_attribute_values": 8,
        "product_variant_attribute_value_options": 8,
    }
    for table, factor in counts.items():
        actual = db.execute(f"SELECT count(*) FROM {table}").fetchone()[0]
        if actual != rows * factor:
            raise RuntimeError(f"Unexpected {table} count: {actual}, expected {rows * factor}")
        print(f"{table}={actual}", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    parser.add_argument("--rows", type=int, choices=[100, 1000, 1_000_000, 100_000_000, 500_000_000], required=True)
    parser.add_argument("--cross-midnight", action="store_true",
                        help="Align the middle page across a UTC day boundary")
    parser.add_argument("--cards", action="store_true", help="Add English cards, media references and four offers per product")
    parser.add_argument("--details", action="store_true", help="Include cards and native Product variant and axis read tables")
    args = parser.parse_args()
    if args.details:
        args.cards = True
    if args.cards and args.rows > 1_000_000:
        parser.error("--cards supports up to one million products")
    seed(args.path, args.rows, cross_midnight=args.cross_midnight, cards=args.cards)
    if args.details:
        with sqlite3.connect(args.path) as db:
            db.executescript(Path(__file__).with_name("catalog_details.sql").read_text())
            verify_details(db, args.rows)
