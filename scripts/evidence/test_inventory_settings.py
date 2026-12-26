import json
from pathlib import Path
import runpy
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


class SettingsInventoryTest(unittest.TestCase):
    def test_nested_inventory_covers_array_items_and_key_only_objects(self):
        inventory = runpy.run_path(str(Path(__file__).with_name("inventory-settings.py")))
        fields = {
            "rules": {"type": "array", "items": {"type": "object", "properties": {
                "allowed": {"type": "object", "object_keys": ["flag"]},
                "freeform": {"type": "object"},
            }}},
        }
        declared = ["rules", "rules[].allowed", "rules[].allowed.flag", "rules[].freeform"]
        self.assertEqual(list(inventory["field_paths"](fields)), declared)
        raw = ('{"rules":[{"allowed":{"flag":true,"private_name":false},'
               '"freeform":{"private_name":false}}, "bad_shape"]}')
        report = inventory["summarize"]([("native", "fixture", raw)], {"fixture": fields})
        self.assertEqual(report["native"]["fixture"], {
            "rows": 1,
            "fields": dict.fromkeys(declared, 1),
            "unknown_keys": 1,
            "invalid_nested_shape": 1,
        })
        self.assertNotIn("private_name", json.dumps(report))

    def test_sqlite_inventory_reports_shapes_without_values_or_unknown_names(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "settings.sqlite"
            db = sqlite3.connect(path)
            db.executescript("""
                CREATE TABLE tenant_modules (module_slug TEXT, settings TEXT);
                CREATE TABLE platform_settings (category TEXT, settings TEXT);
            """)
            db.executemany("INSERT INTO tenant_modules VALUES (?, ?)", [
                ("blog", "{}"),
                ("blog", "{"),
                ("blog", "[]"),
                ("blog", '{"comments_mode":"open","comments_port_timeout_ms":1234567,"private_key":"private_value"}'),
                ("private_slug", '{"private_key":1}'),
                ("forum", '{"posting_policy_topic_create_limit":{"maximum_count":2,"private_key":3}}'),
                ("cache", '{"redis_url":"private_value"}'),
            ])
            db.execute("INSERT INTO platform_settings VALUES (?, ?)",
                       ("oauth", '{"providers":[{"secret":"private_value"}]}'))
            db.commit()
            db.close()
            before = path.read_bytes()
            output = subprocess.check_output([
                sys.executable, str(Path(__file__).with_name("inventory-settings.py")),
                "--sqlite", str(path),
            ])
            self.assertNotIn(b"private_", output)
            self.assertNotIn(b"1234567", output)
            self.assertEqual(path.read_bytes(), before)
        report = json.loads(output)["stored"]
        self.assertNotIn("seo", report["native"])
        self.assertEqual(report["native"]["blog"], {
            "rows": 4, "empty": 1, "invalid_json": 1, "non_object": 1, "unknown_keys": 1,
            "fields": {"comments_mode": 1},
            "review_fields": {"comments_port_timeout_ms": 1},
        })
        self.assertEqual(report["native"]["<unknown>"], {"rows": 1})
        self.assertEqual(report["native"]["forum"]["unknown_keys"], 1)
        self.assertEqual(report["native"]["forum"]["fields"]["posting_policy_topic_create_limit.maximum_count"], 1)
        self.assertEqual(report["native"]["cache"]["secret_candidates"], 1)
        self.assertEqual(report["platform"]["oauth"]["secret_candidates"], 1)


if __name__ == "__main__":
    unittest.main()
