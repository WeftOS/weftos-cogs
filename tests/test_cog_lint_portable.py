"""cog_lint --strict-portable allows the shared crates in this repository as path
dependencies and rejects any other path."""
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import cog_lint  # noqa: E402


def p001_with(dep_path: str) -> list[dict]:
    """Copy bme280 into a scratch repo, add one path dependency, lint with --strict-portable."""
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        dest = tmp_root / "src" / "cogs" / "bme280"
        shutil.copytree(ROOT / "src" / "cogs" / "bme280", dest, ignore=shutil.ignore_patterns("target"))
        cargo = dest / "Cargo.toml"
        cargo.write_text(cargo.read_text() + f'\n[dependencies]\nshared = {{ path = "{dep_path}" }}\n')
        report = cog_lint.run(tmp_root, strict_portable=True)
        return [f for f in report["findings"] if f["check"] == "P001"]


class PortablePaths(unittest.TestCase):
    def test_the_shared_crates_are_allowed(self):
        for name in ("cog-sensor-sources", "cog-ring-core"):
            self.assertEqual(p001_with(f"../../../crates/{name}"), [], name)

    def test_any_other_path_is_rejected_and_the_message_lists_the_allowed_ones(self):
        (f,) = p001_with("../../../crates/other")
        self.assertEqual(f["level"], "error")
        self.assertIn("cog-sensor-sources", f["message"])
        self.assertIn("cog-ring-core", f["message"])

    def test_every_cog_in_this_repo_passes_p001(self):
        report = cog_lint.run(ROOT, strict_portable=True)
        self.assertEqual([f for f in report["findings"] if f["check"] == "P001"], [])


if __name__ == "__main__":
    unittest.main()
