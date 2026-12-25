#!/usr/bin/env python3
"""Checks of the runner itself. The checkers have `eval.py prove`."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import eval as runner


def outcome(passed=True, **values):
    return dict(passed=passed, requests=2, input=1000, cached=400, output=50, missing=0,
                seconds=4.0, questions=0, agents=0, problems=[], answer="") | values


def result(**tasks):
    items = [dict(name=name, version="v1", **runner.total(runs), runs=runs)
             for name, runs in tasks.items()]
    return dict(schema=1, live=True, model="m", effort=None, jobs=1, complete=True, tasks=items)


class Numbers(unittest.TestCase):
    def test_a_missing_count_hides_the_cache_share(self):
        self.assertEqual(runner.total([outcome(), outcome(input=3000)])["cache_share"], 0.2)
        self.assertIsNone(runner.total([outcome(), outcome(missing=1)])["cache_share"])
        self.assertIsNone(runner.total([])["cache_share"])

    def test_a_comparison_uses_only_tasks_of_the_same_version(self):
        before = result(a=[outcome(False)] * 2, b=[outcome()], c=[outcome()])
        after = result(a=[outcome(), outcome(False, input=500)], b=[outcome()], d=[outcome()])
        after["tasks"][1]["version"] = "v2"
        after["model"] = "n"
        found = runner.compare(before, after)
        self.assertEqual([task["name"] for task in found["tasks"]], ["a"])
        self.assertEqual(found["changed_tasks"], ["b"])
        self.assertEqual((found["only_before"], found["only_after"]), (["c"], ["d"]))
        self.assertEqual(found["differences"], ["model"])
        self.assertEqual((found["before"]["passed"], found["after"]["passed"]), (0, 1))
        text = runner.table(found)
        self.assertIn("0/2 → 1/2", text)
        self.assertIn("1,000 → 750 (-25%)", text)

    def test_unknown_usage_is_never_shown_as_a_saving(self):
        found = runner.compare(result(a=[outcome()]), result(a=[outcome(input=0, missing=1)]))
        self.assertNotIn("-100%", runner.table(found))
        self.assertIn("unknown", runner.table(found))

    def test_only_what_affects_the_outcome_changes_the_version(self):
        with tempfile.TemporaryDirectory() as path:
            task = dict(folder=Path(path))
            (task["folder"] / "check.py").write_text("one")
            first = runner.version(task)
            (task["folder"] / "solutions.json").write_text("{}")
            self.assertEqual(runner.version(task), first)
            (task["folder"] / "check.py").write_text("two")
            self.assertNotEqual(runner.version(task), first)


class Runs(unittest.TestCase):
    """The fixture provider plays tasks that end in unusual ways."""

    @classmethod
    def setUpClass(cls):
        cls.folder = tempfile.TemporaryDirectory(dir="/tmp", prefix="he-")
        cls.home = Path(cls.folder.name).resolve()
        cls.service = runner.Service(cls.home, runner.programs(cls.home, False), False)
        cls.service.__enter__()

    @classmethod
    def tearDownClass(cls):
        cls.service.__exit__()
        cls.folder.cleanup()

    def play(self, steps, **values):
        folder = Path(tempfile.mkdtemp(dir=self.home))
        (folder / "files").mkdir()
        (folder / "files/start").touch()
        (folder / "check.py").write_text(
            "def check(project, original, answer):\n"
            "    if not (project / 'done').exists():\n        yield 'Not done'\n")
        task = dict(name="sample", folder=folder, messages=[{"text": "Go"}]) | values
        solution = [dict(steps=steps, answer="Finished.")] * len(task["messages"])
        return runner.judge(self.service, task, self.home / "work", {}, solution)[0]

    def test_a_result_counts_requests_and_tokens_of_the_whole_chat(self):
        child = json.dumps([["Checked."]])
        found = self.play(["touch done", dict(name="agent", args=dict(task="fixture:" + child)),
                           dict(name="wait", args={"for": "child"})])
        self.assertTrue(found["passed"], found)
        self.assertEqual((found["requests"], found["agents"]), (5, 1))
        self.assertEqual((found["input"], found["cached"], found["output"]), (500, 200, 110))
        self.assertEqual(found["answer"], "Finished.")

    def test_a_question_is_skipped(self):
        ask = dict(name="ask", args=dict(questions=[dict(id="a", title="Which one?")]))
        found = self.play(["touch done", ask, dict(name="wait", args={"for": "answer"})])
        self.assertTrue(found["passed"], found)
        self.assertEqual(found["questions"], 1)

    def test_work_past_the_limit_is_stopped_and_fails(self):
        found = self.play(["touch done", "sleep 60"], timeout=2)
        self.assertEqual(found["problems"], ["Out of time"])
        self.assertLess(found["seconds"], 30)

    def test_a_failed_run_never_passes(self):
        found = self.play(["touch done", dict(name="")])
        self.assertFalse(found["passed"], found)
        self.assertIn("The run ended as failed", found["problems"][0])

    def test_a_late_message_becomes_a_new_turn(self):
        found = self.play(["touch done"], messages=[
            {"text": "Go"}, {"text": "More", "after": {"file": "never"}}])
        self.assertTrue(found["passed"], found)
        self.assertEqual(found["requests"], 4)

    def test_a_broken_checker_stops_the_evaluation(self):
        task = dict(name="sample", folder=self.home)
        with self.assertRaisesRegex(RuntimeError, "checker of sample failed"):
            runner.check(task, self.home, self.home, "")


if __name__ == "__main__":
    unittest.main()
