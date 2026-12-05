"""Release boundaries, image integrity, and relocatable runtime tests."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("mac_package", Path(__file__).with_name("package.py"))
package = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(package)


class PackageTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name).resolve()
        for filename in ("kernel.bin", "system.img"):
            (self.root / filename).write_bytes(filename.encode())
        self.manifest = {key: {"sha256": package.sha256(self.root / name)}
                         for name, key in (("kernel.bin", "kernel"), ("system.img", "system"))}
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))

    def tearDown(self):
        self.temporary.cleanup()

    def test_only_boot_images_are_selected(self):
        for name in ("workspace.img", "auth-token", "runtime.log"):
            (self.root / name).write_bytes(b"private")
        self.assertEqual(set(package.guest_files(self.root)), {"kernel.bin", "system.img"})

    def test_original_grok_bot_icon_is_copied_unchanged(self):
        icon = package.make_icon(self.root)
        self.assertEqual(package.sha256(icon),
                         "ec87585a25f1a57ec40c28374c96fe6c79fad95f605e4cb528d617939b460716")

    def test_modified_guest_image_is_rejected(self):
        (self.root / "system.img").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "hash verification"):
            package.guest_files(self.root)

    def test_verified_fictional_demo_is_rejected(self):
        self.manifest["fictional_demo"] = True
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))
        with self.assertRaisesRegex(ValueError, "Fictional demo images"):
            package.guest_files(self.root)

    def test_symlink_guest_image_is_rejected(self):
        (self.root / "system.img").unlink()
        (self.root / "system.img").symlink_to("kernel.bin")
        self.manifest["system"]["sha256"] = package.sha256(self.root / "kernel.bin")
        (self.root / "manifest.json").write_text(json.dumps(self.manifest))
        with self.assertRaisesRegex(ValueError, "hash verification"):
            package.guest_files(self.root)

    def test_private_path_crossing_scan_boundary_is_rejected(self):
        (self.root / "system.img").write_bytes(b"a" * (1024 * 1024 - 3) + b"/Users/" + b"private/build")
        with self.assertRaisesRegex(ValueError, "Private build path.*system.img"):
            package.check_private_paths(self.root)

    def test_clean_payload_passes_scan(self):
        package.check_private_paths(self.root)

    def test_system_libraries_do_not_need_bundling(self):
        self.assertIsNone(package.resolve_library("/System/Library/Frameworks/Cocoa.framework/Cocoa",
                                                 self.root / "runtime", self.root / "runtime"))
        self.assertIsNone(package.resolve_library("/usr/lib/libSystem.B.dylib",
                                                 self.root / "runtime", self.root / "runtime"))

    def test_relative_dependency_resolution(self):
        library = self.root / "libexample.dylib"
        library.write_bytes(b"library")
        for name in ("@loader_path/libexample.dylib", "@executable_path/libexample.dylib"):
            self.assertEqual(package.resolve_library(name, self.root / "runtime", self.root / "runtime"), library)
        with patch.object(package, "rpaths", return_value=["@loader_path"]):
            self.assertEqual(package.resolve_library("@rpath/libexample.dylib", self.root / "runtime",
                                                     self.root / "runtime"), library)

    def test_missing_dependency_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "Unresolved runtime dependency"):
            package.resolve_library("@loader_path/missing.dylib", self.root / "runtime", self.root / "runtime")

    def test_runtime_cannot_exceed_declared_macos_floor(self):
        with patch.object(package, "output", side_effect=["arm64", "cmd LC_BUILD_VERSION\n minos 27.2\n"]):
            with self.assertRaisesRegex(ValueError, "Runtime requires macOS 27.2"):
                package.thin_copy(self.root / "runtime", self.root / "copy")

    def test_nested_bundle_identity_and_supported_floor(self):
        outer = package.bundle_info("GrokOS", package.BUNDLE_ID, "0.1.0", True)
        inner = package.bundle_info("qemu-system-aarch64", "org.grokos.runtime", "0.1.0")
        self.assertTrue(outer["LSUIElement"])
        self.assertFalse(inner["LSUIElement"])
        self.assertEqual(inner["CFBundleDisplayName"], "GrokOS")
        self.assertEqual(outer["LSMinimumSystemVersion"], "13.0")
        self.assertEqual(outer["LSArchitecturePriority"], ["arm64"])


if __name__ == "__main__":
    unittest.main()
