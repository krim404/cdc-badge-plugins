"""Runs the Node tests of the web installer (webflasher/js), skipped without node.

Run from the repo root: python3 -m unittest discover -s tools/tests
"""

import shutil
import subprocess
import unittest
from pathlib import Path

NODE_TESTS = Path(__file__).resolve().parent / "webflasher_api_level.test.mjs"


@unittest.skipUnless(shutil.which("node"), "node is not installed")
class WebflasherNodeTests(unittest.TestCase):
    def test_node_suite(self):
        result = subprocess.run(["node", "--test", str(NODE_TESTS)],
                                capture_output=True, text=True, check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
