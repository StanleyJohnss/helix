#!/usr/bin/env python3
"""Checks of the runner itself. The checkers have `eval.py prove`."""

import argparse
from contextlib import closing
import io
import json
from pathlib import Path
import sqlite3
import sys
import tempfile
import unittest
from unittest.mock import patch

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
    def test_cache_drops_follow_each_lane_and_rereads_count_once_per_turn(self):
        with tempfile.TemporaryDirectory() as home:
            service = argparse.Namespace(home=Path(home))
            with closing(sqlite3.connect(service.home / "history.sqlite3")) as db:
                db.executescript("""
                    CREATE TABLE runs(id, thread, parent);
                    CREATE TABLE requests(id, run, kind DEFAULT 'model', status DEFAULT 'completed',
                        duration_ms, attempts DEFAULT 1, input DEFAULT 100, cached, output DEFAULT 1);
                    CREATE TABLE calls(id, run, turn, started);
                    INSERT INTO runs VALUES ('a','t',NULL),('b','t','a'),('c','t','a'),('d','t',NULL);
                    INSERT INTO requests(id,run,cached) VALUES (1,'a',90),(2,'b',70),(3,'c',5),
                        (4,'b',80),(5,'d',30);
                    INSERT INTO requests(id,run,cached,attempts) VALUES (6,'c',4,2),(7,'c',3,1);
                    INSERT INTO calls VALUES ('x','b',4,1),('y','b',4,1);
                """)
                old = runner.model_turns(service, "t")
                db.executescript("""
                    ALTER TABLE requests ADD COLUMN transport;
                    ALTER TABLE requests ADD COLUMN replay_reason;
                    ALTER TABLE requests ADD COLUMN previous_response_id;
                    ALTER TABLE requests ADD COLUMN matched_prefix_bytes;
                    ALTER TABLE requests ADD COLUMN matched_prefix_ratio;
                    UPDATE requests SET transport='ws_full',replay_reason='first_turn';
                    UPDATE requests SET transport='ws_delta',replay_reason=NULL WHERE id=4;
                    UPDATE requests SET replay_reason='ws_idle_drop' WHERE id=5;
                    UPDATE requests SET replay_reason='in_flight_steer' WHERE id=6;
                    CREATE TABLE read_samples(request_id, truncated_reads, truncated_recalls,
                        ccm_full, repeated_sources, repeated_files, rereads, reread_turns, reread_input_tokens);
                    INSERT INTO read_samples VALUES (4,1,1,1,1,0,2,1,100);
                    ALTER TABLE runs ADD COLUMN context_window INTEGER DEFAULT 272000;
                    CREATE TABLE context_samples(request_id, revision, operation,
                        estimated_saved_tokens, estimated_reprocessed_tokens, break_even_requests);
                    INSERT INTO context_samples VALUES (4,1,'edit',7000,1200,4),(7,2,'auto',NULL,NULL,NULL);
                """)
            turns = runner.model_turns(service, "t")
        usage = dict(input=700, cached=282, requests=8)
        found = runner.compare(result(a=[outcome(model_turns=old, **usage)]),
                               result(a=[outcome(model_turns=turns, automatic_compactions=1, **usage)]))
        before, after = found["before"], found["after"]
        self.assertIsNone(before["ws_delta_share"])
        self.assertIsNone(before["rereads"])
        self.assertNotIn("context_revision", old[3])
        self.assertEqual(turns[3]["catalog_window"], 272000)
        self.assertEqual(turns[3]["context_operation"], "edit")
        self.assertEqual(turns[3]["estimated_saved_tokens"], 7000)
        self.assertEqual(turns[6]["context_operation"], "auto")
        self.assertEqual(after["automatic_compactions"], 1)
        self.assertIsNone(before["automatic_compactions"])
        self.assertEqual(after["root_cache_share"], .6)
        self.assertEqual(after["subagent_cache_share"], .324)
        self.assertEqual(after["ws_delta_share"], .1429)
        self.assertEqual(after["replay_reasons"]["in_flight_steer"], 1)
        self.assertEqual(after["cache_comparisons"], 2)
        self.assertEqual(after["cache_drops"], {"ws_idle_drop": 1})
        self.assertEqual((after["rereads"], after["reread_turns"], after["reread_input_tokens"]), (2, 1, 100))
        self.assertEqual(after["uncached"], 418)
        self.assertIn("ws_idle_drop", runner.table(found))

    def test_scripted_and_required_memory_calls_do_not_count_as_autonomous(self):
        calls = {"memory.plan": 1, "memory.edit": 2}
        samples = [outcome(tool_calls=calls, prompted_memory=label)
                   for label in (None, runner.PROMPTED_MEMORY["memory-handoff"],
                                 runner.PROMPTED_MEMORY["noisy-repair"], [])]
        counts = runner.context_metrics(samples)
        self.assertEqual((counts["autonomous_memory_plan"], counts["autonomous_memory_edit"]), (2, 2))
        self.assertIsNone(runner.context_metrics(samples[:2])["autonomous_memory_edit"])

    def test_tokens_leave_out_attempts_with_missing_counts(self):
        self.assertEqual(runner.total([outcome(), outcome(input=3000)])["cache_share"], 0.2)
        found = runner.total([outcome(), outcome(input=9, missing=1)])
        self.assertEqual((found["measured"], found["input"], found["requests"]), (1, 1000, 4))
        self.assertIsNone(runner.total([outcome(missing=1)])["cache_share"])

    def test_missing_attempts_never_look_like_a_saving(self):
        big = [outcome(requests=20, input=9000)] * 3
        found = runner.compare(result(a=[outcome()] * 3, b=big), result(a=[outcome()] * 3, b=big[:1]))
        for key in ("requests", "input", "seconds"):
            self.assertEqual(found["before"][key], found["after"][key])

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
        self.assertIn("Not in the tokens of All: a", runner.table(found))

    def test_distributions_only_use_measured_shares_and_keep_past_results_readable(self):
        old = [outcome(seconds=2), outcome(seconds=8, missing=1)]
        new = [outcome(seconds=3, cached=0, tool_rounds=1),
               outcome(seconds=8, cached=800, tool_rounds=3),
               outcome(seconds=9, input=0, cached=0, tool_rounds=2)]
        found = runner.compare(result(a=old), result(a=new))
        first, last = found["before"], found["after"]
        self.assertEqual((first["seconds_median"], first["seconds_p95"]), (5, 8))
        self.assertEqual(first["cache_distribution"]["count"], 1)
        self.assertEqual(last["cache_distribution"],
                         dict(count=2, p10=0, median=0.4, p90=0.8))
        self.assertIsNone(first["tool_rounds"])
        self.assertEqual(found["tasks"][0]["after"]["tool_rounds"], 2)
        self.assertIn("unknown", runner.table(found))

    def test_each_failed_attempt_has_one_primary_reason(self):
        runs = [outcome(False, problems=["Out of time", "missing file"]),
                outcome(False, problems=["missing file"]),
                outcome(False, problems=["The run ended as failed: unavailable"])]
        found = runner.compare(result(a=runs), result(a=[outcome()]))
        self.assertEqual(found["before"]["failures"],
                         {"Out of time": 1, "missing file": 1, "The run ended as failed": 1})
        self.assertEqual(found["after"]["failures"], {})
        self.assertIn("missing file", runner.table(found))

    def test_serial_children_do_not_count_as_parallel(self):
        def start(child):
            return dict(kind="activity", run=child, data=dict(tool="agent", parent="root"))

        end = dict(kind="job", data=dict(child="a", status="completed"))
        self.assertEqual(runner.peak_agents([start("a"), end, start("b")]), 1)
        self.assertEqual(runner.peak_agents([start("a"), start("b"), end]), 2)

    def test_a_failed_call_cannot_satisfy_an_explicit_tool_requirement(self):
        events = [
            dict(kind="tool", data=dict(operation_id="a", tool="memory", op="recall")),
            dict(kind="result", data=dict(operation_id="a", status="failed")),
            dict(kind="tool", data=dict(operation_id="b", tool="workspace", op="code")),
            dict(kind="result", data=dict(operation_id="b", status="running")),
            dict(kind="job", data=dict(job="b", status="success")),
        ]
        calls, completed = runner.tool_counts(events)
        self.assertEqual(calls, {"memory.recall": 1, "workspace.code": 1})
        self.assertEqual(completed, {"workspace.code": 1})

    def test_only_what_affects_the_outcome_changes_the_version(self):
        with tempfile.TemporaryDirectory() as path:
            task = dict(folder=Path(path))
            (task["folder"] / "check.py").write_text("one")
            first = runner.version(task)
            (task["folder"] / "solutions.json").write_text("{}")
            (task["folder"] / "solutions.py").write_text("def solutions(): return {}")
            self.assertEqual(runner.version(task), first)
            (task["folder"] / "check.py").write_text("two")
            self.assertNotEqual(runner.version(task), first)


class Isolation(unittest.TestCase):
    def test_unattended_keychain_refusal_leaves_no_scored_attempts(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(runner, "programs"), \
                patch.object(runner, "Service") as service, patch.object(runner, "play") as play:
            home = Path(folder)
            args = argparse.Namespace(tasks=["long-trail"], state=home, live=True, no_keychain_ui=True,
                                      repeat=3, jobs=1, model="m", effort="medium", output=home / "result.json")
            client = service.return_value.__enter__.return_value
            client.call.side_effect = [
                {"provider": {"connected": True, "account": "sample"}},
                RuntimeError("Keychain access failed."),
            ]
            play.return_value = ({"long-trail": []}, False)
            with patch("sys.stderr", new_callable=io.StringIO) as error, patch("sys.stdout"):
                self.assertEqual(runner.run(args), 1)
            self.assertTrue(service.call_args.kwargs["no_keychain_ui"])
            client.call.assert_called_with("provider.limits", account="sample", if_stale=True)
            self.assertIn("Keychain access failed", error.getvalue())
            play.assert_not_called()
            result = json.loads(args.output.read_text())
            self.assertFalse(result["complete"])
            self.assertEqual(result["total"]["attempts"], 0)

    def test_completed_projects_leave_the_attempt_tree_but_remain_available_for_review(self):
        with tempfile.TemporaryDirectory() as path:
            work = Path(path).resolve() / "work"
            task = dict(folder=Path(path))
            service = argparse.Namespace(live=True)
            projects = []

            def finish(service, task, project, options, solution):
                projects.append(project)
                self.assertFalse(any(project.glob("../../*/project/previous")))
                (project / "previous").write_text("saved")
                return {}, "", None

            with patch.object(runner, "attempt", finish), patch.object(runner, "check", return_value=[]):
                for _ in range(2):
                    _, place = runner.judge(service, task, work, {})
                    self.assertEqual((place / "project/previous").read_text(), "saved")
            self.assertEqual(len(list(work.glob("*/project/previous"))), 2)
            self.assertFalse(any(project.exists() for project in projects))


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
        self.assertEqual(found["tool_rounds"], 3)
        self.assertEqual(found["tool_calls"], {"workspace.bash": 1, "agent": 1, "wait": 1})

    def test_code_callbacks_are_calls_in_the_same_tool_round(self):
        code = "tool('jobs', {}); return tool('workspace', {op:'bash', command:'touch done'})"
        found = self.play([dict(name="workspace", args=dict(op="code", script=code))])
        self.assertTrue(found["passed"], found)
        self.assertEqual(found["tool_rounds"], 1)
        self.assertEqual(found["tool_calls"], {"workspace.code": 1, "workspace.bash": 1, "jobs": 1})

    def test_a_question_is_skipped(self):
        ask = dict(name="ask", args=dict(questions=[dict(id="a", title="Which one?")]))
        found = self.play(["touch done", ask, dict(name="wait", args={"for": "answer"})])
        self.assertTrue(found["passed"], found)
        self.assertEqual(found["questions"], 1)

    def test_work_past_the_limit_is_stopped_and_fails(self):
        found = self.play(["touch done", "sleep 60"], timeout=2)
        self.assertEqual(found["problems"], ["Out of time"])
        self.assertLess(found["seconds"], 30)

    def test_stopping_after_send_cancels_the_run_before_the_project_moves(self):
        call = self.service.call
        sent = {}

        def stop_after_send(cmd, **args):
            result = call(cmd, **args)
            if cmd == "send":
                sent.update(thread=args["thread"], run=result["run"])
                self.service.stop.set()
            return result

        try:
            with patch.object(self.service, "call", stop_after_send), self.assertRaisesRegex(RuntimeError, "Stopped"):
                self.play([dict(name="wait", args={"for": "timer", "seconds": 60})])
        finally:
            self.service.stop.clear()
        snapshot = call("snapshot", thread=sent["thread"])
        states = {run["id"]: run["status"] for run in snapshot["runs"]}
        self.assertEqual(states[sent["run"]], "cancelled")

    def test_a_failed_run_never_passes(self):
        found = self.play(["touch done", dict(name="")])
        self.assertFalse(found["passed"], found)
        self.assertIn("The run ended as failed", found["problems"][0])

    def test_a_late_message_becomes_a_new_turn(self):
        found = self.play(["touch done"], messages=[
            {"text": "Go"}, {"text": "More", "after": {"file": "never"}}])
        self.assertTrue(found["passed"], found)
        self.assertEqual(found["requests"], 4)

    def test_mid_run_followup_requires_delivery_to_the_original_run(self):
        messages = [{"text": "Go"}, {"text": "More", "after": {"file": "signal", "delivery": "next_safe"}}]
        found = self.play(["touch done"], messages=messages)
        self.assertIn("missed", found["problems"][0])
        found = self.play(["touch done signal", dict(name="wait", args={"for": "timer", "seconds": 3})],
                          messages=messages, min_root_turns=4, min_turns=4)
        self.assertEqual(found["problems"], ["Expected at least 4 completed model turns",
                                             "Expected at least 4 completed root turns"])

    def test_an_error_keeps_the_finished_attempts(self):
        def task(name, **values):
            folder = Path(tempfile.mkdtemp(dir=self.home))
            (folder / "check.py").write_text("def check(*_):\n    return []\n")
            return dict(name=name, folder=folder, messages=[{"text": "Go"}]) | values
        good, bad = task("good"), task("bad", messages=[{"text": "Go"}] * 2)
        play = [dict(steps=["true"], answer="Finished.")]
        args = argparse.Namespace(jobs=1, repeat=1)
        try:
            attempts, stopped = runner.play(self.service, [good, bad, task("late")],
                                            self.home / "work", args,
                                            dict(good=play, bad=play, late=play))
        finally:
            self.service.stop.clear()
        self.assertTrue(stopped)
        self.assertEqual([len(attempts[name]) for name in ("good", "bad", "late")], [1, 0, 0])

    def test_a_second_run_never_uses_the_service_of_the_first(self):
        for _ in range(3):
            with self.assertRaisesRegex(RuntimeError, "Another"):
                with runner.Service(self.home, self.service.program, False):
                    pass

    def test_a_broken_checker_stops_the_evaluation(self):
        task = dict(name="sample", folder=self.home)
        with self.assertRaisesRegex(RuntimeError, "checker of sample failed"):
            runner.check(task, self.home, self.home, "")


if __name__ == "__main__":
    unittest.main()
