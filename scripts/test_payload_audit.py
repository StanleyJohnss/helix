"""An expected prefix change must not hide other changes to the same request."""

from contextlib import redirect_stdout
import io
import unittest
from unittest.mock import patch

import payload_audit as audit


class PayloadAuditTest(unittest.TestCase):
    def test_attaching_a_video_does_not_allow_a_model_switch(self):
        first = dict(model="original", prompt_cache_key="chat",
                     tools=[{"type": "web_search"}], input=[{"content": "A"}])
        video = dict(first, tools=[*first["tools"], {"type": "video_read", "execution": "client"}])
        with patch.object(audit, "isolated") as home, patch.dict(audit.SCENARIOS, video=lambda _: ["r"]):
            chats = home.return_value.__enter__.return_value
            chats.query.return_value = []
            chats.bodies.return_value = [
                dict(kind="model", run="r", raw=audit.compact(body), body=body)
                for body in (first, first, video)
            ]
            with redirect_stdout(io.StringIO()):
                self.assertTrue(audit.audit("video", False, None))
                video["model"] = "other"
                chats.bodies.return_value[-1]["raw"] = audit.compact(video)
                self.assertFalse(audit.audit("video", False, None))
