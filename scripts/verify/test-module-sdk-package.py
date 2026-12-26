#!/usr/bin/env python3
"""Focused registry-index acceptance tests; no live publication is implied."""

import importlib.util
import json
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "sdk_package", Path(__file__).with_name("verify-module-sdk-package.py")
)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class RegistryIndexContract(unittest.TestCase):
    digest = "a" * 64
    release = {
        "name": "rustok-module-sdk",
        "vers": "0.1.0",
        "cksum": digest,
        "yanked": False,
    }

    @staticmethod
    def index(*rows):
        return b"\n".join(json.dumps(row).encode() for row in rows)

    def test_exact_release_is_required(self):
        other = dict(self.release, vers="0.2.0", cksum="b" * 64)
        MODULE.verify_registry_index(self.index(other, self.release), "0.1.0", self.digest)
        for rows in ([], [other], [self.release, self.release]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                MODULE.verify_registry_index(self.index(*rows), "0.1.0", self.digest)

    def test_yanked_or_substituted_release_is_refused(self):
        for row in (
            dict(self.release, yanked=True),
            dict(self.release, name="other-sdk"),
            dict(self.release, cksum="b" * 64),
            {key: value for key, value in self.release.items() if key != "yanked"},
        ):
            with self.subTest(row=row), self.assertRaises(ValueError):
                MODULE.verify_registry_index(self.index(row), "0.1.0", self.digest)


if __name__ == "__main__":
    unittest.main()
