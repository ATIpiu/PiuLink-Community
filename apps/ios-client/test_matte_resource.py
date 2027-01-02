"""Exercise the Android-to-iOS resource conversion without an Xcode installation."""
import re
import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path


class MatteResourceTest(unittest.TestCase):
    def test_localized_page_builds_for_both_distribution_modes(self):
        script = Path(__file__).with_name("prepare-matte-web.py")
        prepare = runpy.run_path(str(script))
        for store in (False, True):
            with self.subTest(app_store=store), tempfile.TemporaryDirectory() as tmp:
                checkout = Path(tmp)
                (checkout / "Limelight").mkdir()
                project = checkout / "Moonlight.xcodeproj" / "project.pbxproj"
                project.parent.mkdir()
                project.write_text(
                    "/* Begin PBXBuildFile section */\n"
                    "/* Begin PBXFileReference section */\n"
                    "FB290E7919B37D81004C83CF /* iPad.storyboard in Resources */,\n",
                    encoding="utf-8",
                )
                prepare["add_matte_resource"](script.resolve().parents[2], checkout, app_store=store)
                html = (checkout / "Limelight" / prepare["RESOURCE"]).read_text(encoding="utf-8")
                self.assertIn(prepare["RESOURCE"], project.read_text(encoding="utf-8"))
                for field in ("hero-remote-code", "hero-remote-pwd"):
                    self.assertRegex(html, rf'id="{field}"[^>]*placeholder="\$\{{tr\(')
                self.assertEqual(bool(re.search(r"<button\b[^>]*openUpdates\(\)", html)), not store)
                scripts = re.findall(r"<script[^>]*>(.*?)</script>", html, re.S)
                self.assertTrue(scripts)
                for source in scripts:
                    subprocess.run(["node", "--check", "-"], input=source.encode(), check=True)


if __name__ == "__main__":
    unittest.main()
