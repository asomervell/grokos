import importlib.util
from pathlib import Path
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("export_source", Path(__file__).with_name("export_source.py"))
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class SourceExportTests(unittest.TestCase):
    def test_private_markers_report_path_without_value(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "source.rs").write_text("private-fixture-value")
            issues = MODULE.audit(root, ["private-fixture-value"])
            self.assertEqual(issues, ["source.rs: private-marker"])

    def test_local_paths_and_tokens_are_detected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = "/".join(("", "Users", "example", "code")) + "/"
            (root / "source.rs").write_text(local + " ghp_" + "a" * 36)
            self.assertEqual(MODULE.audit(root, []), ["source.rs: local-home-path", "source.rs: github-token"])

    def test_terminal_example_uses_generic_identity(self):
        source = b"/".join((b"", b"Users", b"df0", b"projects", b"vibeOS"))
        result = MODULE.transform("libs/term/examples/demo.rs", source + b" df0@vibeos")
        self.assertEqual(result, b"/home/demo/projects/grokos demo@grokos")

    def test_guest_license_and_image_notice_stay_distinct(self):
        self.assertEqual(MODULE.transform("experiments/grok-native/guest/Cargo.toml", b'license = "MIT"'), b'license = "Apache-2.0"')
        result = MODULE.transform("experiments/grok-native/desktop.py", b'(ROOT / "LICENSE").read_bytes()')
        self.assertIn(b"vibeOS-MIT.txt", result)

    def test_refuses_unowned_destination(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "unrelated").write_text("keep")
            with self.assertRaisesRegex(ValueError, "Nonempty destination"):
                MODULE.export(Path(__file__).resolve().parents[2], root, [])
            self.assertEqual((root / "unrelated").read_text(), "keep")

    def test_receipt_cannot_escape_destination(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(ValueError, "unsafe path"):
                MODULE.output_path(Path(directory), "../unrelated")

    def test_existing_symlink_is_not_followed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "linked").symlink_to(root, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "symlink"):
                MODULE.output_path(root, "linked/source.rs")


if __name__ == "__main__":
    unittest.main()
