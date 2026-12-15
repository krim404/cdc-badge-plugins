"""Tests for tools/generate_catalog.py: catalog content and file checksums.

Run from the repo root: python3 -m unittest discover -s tools/tests
"""

import hashlib
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import generate_catalog  # noqa: E402

BASE_URL = "https://example.org/rel"


def write_plugin(root: Path, top: str, plugin_id: str, lang: bool = False,
                 extra: dict = None) -> None:
    plugin_dir = root / top / plugin_id
    plugin_dir.mkdir(parents=True)
    meta = {"id": plugin_id, "version": "1.0.0", "host_api_level_min": "0.8",
            "linear_memory_kb": 64, "capabilities": {"wifi": True}, **(extra or {})}
    (plugin_dir / "meta.json").write_text(json.dumps(meta), encoding="utf-8")
    dist = root / "dist"
    dist.mkdir(exist_ok=True)
    (dist / f"{plugin_id}.wasm").write_bytes(b"\0asm" + plugin_id.encode())
    (dist / f"{plugin_id}.meta.json").write_text(json.dumps(meta), encoding="utf-8")
    if lang:
        (dist / f"{plugin_id}.lang.json").write_text('{"de":{}}', encoding="utf-8")


class GenerateCatalogTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def catalog(self) -> dict:
        return generate_catalog.build_catalog(self.root, BASE_URL, "v1", self.root / "dist")

    def test_only_shipped_plugins_without_exclusions_are_listed(self):
        write_plugin(self.root, "plugins", "webserver")
        write_plugin(self.root, "plugins", "sdk_probe")
        write_plugin(self.root, "examples", "hello_world")
        ids = [p["id"] for p in self.catalog()["plugins"]]
        self.assertEqual(ids, ["webserver"])

    def test_every_file_carries_its_sha256_and_size(self):
        write_plugin(self.root, "plugins", "matrix", lang=True)
        write_plugin(self.root, "plugins", "snake")
        matrix, snake = self.catalog()["plugins"]
        for entry in (matrix, snake):
            plugin_id = entry["id"]
            for kind, name in (("wasm", f"{plugin_id}.wasm"), ("meta", f"{plugin_id}.meta.json"),
                               ("lang", f"{plugin_id}.lang.json")):
                path = self.root / "dist" / name
                if not path.is_file():
                    self.assertNotIn(f"{kind}_url", entry)
                    continue
                data = path.read_bytes()
                self.assertEqual(entry[f"{kind}_url"], f"{BASE_URL}/{name}")
                self.assertEqual(entry[f"{kind}_sha256"], hashlib.sha256(data).hexdigest())
                self.assertEqual(entry[f"{kind}_size"], len(data))
        self.assertIn("lang_sha256", matrix)
        self.assertNotIn("lang_url", snake)

    def test_icon_fields_are_copied_only_when_set(self):
        bitmap = "F" * 64
        write_plugin(self.root, "plugins", "matrix", extra={"icon_bitmap": bitmap})
        write_plugin(self.root, "plugins", "snake", extra={"icon": "game"})
        write_plugin(self.root, "plugins", "webserver")
        matrix, snake, webserver = self.catalog()["plugins"]
        self.assertEqual(matrix["icon_bitmap"], bitmap)
        self.assertNotIn("icon", matrix)
        self.assertEqual(snake["icon"], "game")
        self.assertNotIn("icon_bitmap", snake)
        self.assertNotIn("icon", webserver)
        self.assertNotIn("icon_bitmap", webserver)

    def test_missing_built_file_stops_the_catalog(self):
        write_plugin(self.root, "plugins", "snake")
        (self.root / "dist" / "snake.wasm").unlink()
        with self.assertRaises(SystemExit):
            self.catalog()


if __name__ == "__main__":
    unittest.main()
