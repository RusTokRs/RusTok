"""Regression cases for the Leptos admin registry audit."""

import contextlib
import io
import tempfile
import unittest
from pathlib import Path

from scripts.audit.admin_module_registry_check import main


class AdminModuleRegistryAuditTests(unittest.TestCase):
    def audit(self, declarations: str, *, crate: bool = True,
              classification: str = "future_ui") -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as workdir:
            root = Path(workdir)
            module = root / "example"
            module.mkdir()
            (root / "apps" / "admin").mkdir(parents=True)
            (root / "apps" / "admin" / "Cargo.toml").write_text(
                '[dependencies]\nexample-admin = { path = "../../example/admin" }\n'
            )
            (root / "modules.toml").write_text('[modules.example]\npath = "example"\n')
            (module / "rustok-module.toml").write_text(
                f'[module]\nslug = "example"\nui_classification = "{classification}"\n'
                + declarations
            )
            if crate:
                (module / "admin" / "src").mkdir(parents=True)
                (module / "admin" / "Cargo.toml").write_text('[package]\nname = "example-admin"\n')
                (module / "admin" / "src" / "lib.rs").write_text("pub fn ExampleAdmin() {}\n")
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                status = main(["admin_module_registry_check.py", workdir])
            return status, output.getvalue()

    def test_support_crate_is_valid_without_a_registered_page(self):
        status, output = self.audit('[provides.admin_support]\nleptos_crate = "example-admin"\n')
        self.assertEqual(status, 0)
        self.assertIn("0 module(s) register an admin UI", output)

    def test_routed_crate_registers_its_page(self):
        status, output = self.audit('[provides.admin_ui]\nleptos_crate = "example-admin"\n')
        self.assertEqual(status, 0)
        self.assertIn("1 module(s) register an admin UI", output)

    def test_future_crate_may_be_unpublished_but_other_crates_need_declarations(self):
        self.assertEqual(self.audit("")[0], 0)
        status, output = self.audit("", classification="full_ui")
        self.assertEqual(status, 1)
        self.assertIn("without a surface or support crate declaration", output)

    def test_support_declaration_requires_a_crate_and_cannot_also_register_a_route(self):
        support = '[provides.admin_support]\nleptos_crate = "example-admin"\n'
        status, output = self.audit(support, crate=False)
        self.assertEqual(status, 1)
        self.assertIn("admin/Cargo.toml is missing", output)
        status, output = self.audit(support + '[provides.admin_ui]\nleptos_crate = "example-admin"\n')
        self.assertEqual(status, 1)
        self.assertIn("declares both admin surface and support", output)


if __name__ == "__main__":
    unittest.main()
