"""Regression check for paired measurements of the same fixture path."""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import scale_load


class ScaleBaselineTest(unittest.TestCase):
    def test_bundle_positions_keep_separate_budgets(self):
        def trial(first, *options):
            argv = ["scale_load.py", "--bundle", "fixture", "fixture", "--pairs", "2", *options]
            # The second pair runs in reverse order. Only slot zero changes.
            rows = [{"open_chat": {"ms": {"median": ms}}} for ms in (first, 20, 20, first)]
            with patch.object(sys, "argv", argv), redirect_stdout(io.StringIO()):
                with patch.object(scale_load, "seed"), patch.object(scale_load, "subprocess"), \
                        patch.object(scale_load, "measure", side_effect=rows):
                    scale_load.main()

        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "baseline.json"
            trial(10, "--save-baseline", str(path))
            self.assertEqual(json.loads(path.read_text())["metrics"],
                             {"bundle[0].open_chat.ms.median": 10, "bundle[1].open_chat.ms.median": 20})
            error = io.StringIO()
            with self.assertRaises(SystemExit) as stopped, redirect_stderr(error):
                trial(16, "--baseline", str(path), "--check-thresholds")
            self.assertEqual(stopped.exception.code, 1)
            self.assertIn("1 of 2 metrics over budget", error.getvalue())


if __name__ == "__main__":
    unittest.main()
