"""Tests for the icon and --wasm checks of tools/validate_manifest.py.

Run from the repo root: python3 -m unittest discover -s tools/tests
"""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import validate_manifest as vm  # noqa: E402

HEADER = b"\0asm\x01\0\0\0"


def section(section_id: int, body: bytes) -> bytes:
    return bytes([section_id, len(body)]) + body


def defined_memory(pages: int) -> bytes:
    # One memory with a maximum; the initial page count is a two-byte LEB128.
    return HEADER + section(5, bytes([1, 1, 0x80 | (pages & 0x7F), pages >> 7, 0x80, 0x01]))


def imported_memory(pages: int) -> bytes:
    func = b"\x03cdc\x01f\x00\x00"
    table = b"\x03cdc\x01t\x01\x70\x01\x01\x02"
    memory = b"\x03cdc\x01m\x02\x00" + bytes([pages])
    return HEADER + section(1, b"\x01\x60\x00\x00") + section(2, b"\x03" + func + table + memory)


class WasmMemoryTest(unittest.TestCase):
    def test_initial_pages_from_memory_section(self):
        self.assertEqual(vm.wasm_initial_memory_pages(defined_memory(17)), 17)
        self.assertEqual(vm.wasm_initial_memory_pages(defined_memory(200)), 200)

    def test_initial_pages_from_imported_memory(self):
        self.assertEqual(vm.wasm_initial_memory_pages(imported_memory(3)), 3)

    def test_cap_rounds_up_to_whole_pages(self):
        vm.check_wasm_memory({"linear_memory_kb": 65}, defined_memory(2))
        vm.check_wasm_memory({}, defined_memory(1))
        with self.assertRaises(vm.ManifestError):
            vm.check_wasm_memory({}, defined_memory(2))
        with self.assertRaises(vm.ManifestError):
            vm.check_wasm_memory({"linear_memory_kb": 1024}, defined_memory(17))


class IconTest(unittest.TestCase):
    BITMAP = "0123456789abcdefABCDEF" + "0" * 42

    def test_valid_icons(self):
        for manifest in ({}, {"icon": "sun"}, {"icon": "plugin"}, {"icon": "glyph:03"},
                         {"icon": "glyph:fe"}, {"icon_bitmap": self.BITMAP},
                         {"icon": "", "icon_bitmap": self.BITMAP}):
            vm.check_icon(manifest)

    def test_invalid_icons(self):
        for manifest in ({"icon": "info2"}, {"icon": "Sun"}, {"icon": "GLYPH:03"},
                         {"icon": "glyph:3"}, {"icon": "glyph:003"}, {"icon": "glyph:00"},
                         {"icon": "glyph:20"}, {"icon": "glyph:FF"},
                         {"icon_bitmap": self.BITMAP[:-1]}, {"icon_bitmap": self.BITMAP + "0"},
                         {"icon_bitmap": "g" + self.BITMAP[1:]},
                         {"icon": "sun", "icon_bitmap": self.BITMAP}):
            with self.assertRaises(vm.ManifestError, msg=manifest):
                vm.check_icon(manifest)


class ApiLevelTest(unittest.TestCase):
    def test_levels_the_host_provides(self):
        for level in ("0.9", "0.9.0", "0.9.3", "0.8.7"):
            vm.check_api_level(level)

    def test_newer_or_malformed_levels(self):
        for level in ("0.9.4", "0.10", "1.0", "0.9.", "0.9.3.1", ".9", "0", "0.9.x", "0.9.65536", ""):
            with self.assertRaises(vm.ManifestError, msg=level):
                vm.check_api_level(level)


if __name__ == "__main__":
    unittest.main()
