"""A failed mutation worker must stop the check before a success report."""

from contextlib import redirect_stdout
import io
import subprocess
import sys
import unittest
from unittest.mock import patch

import mutations


class MutationTest(unittest.TestCase):
    def test_failed_build_copy_cannot_count_as_a_detected_mutation(self):
        output = io.StringIO()
        error = subprocess.CalledProcessError(1, ["cp", "-cR"])
        with patch.object(sys, "argv", ["mutations.py", "read-other-memory"]), \
                patch.object(mutations, "prepare", side_effect=error), redirect_stdout(output):
            with self.assertRaises(subprocess.CalledProcessError):
                mutations.main()
        self.assertNotIn("removals were noticed", output.getvalue())
