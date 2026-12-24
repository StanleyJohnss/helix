# Step icons

The glyphs of run steps in the chat, activity panel and subagent transcripts. Open [index.html](index.html) to see the set; run `python3 build.py` after changing the table.

- **Drawing.** `macos/UI/StepIcons.swift`: a 16 pt grid, 1.4 pt line, round caps. A static part, a moving part and one motion per kind.
- **Choosing.** `macos/UI/StepKind.swift` maps the recorded tool, operation, surface and action to a kind. `macos/UI/Tests/check-steps.sh` checks it. Events saved before surfaces were recorded fall back to their title.
- **States.** Running loops the motion. Finishing while on screen plays one short settle (a pop on success, a shake on failure). Failed steps turn red with a cross in the corner. Stopped and unknown steps stay quiet.
- **Cost.** Settled rows are a canvas. Running rows use Core Animation layers, which pause offscreen (`HelixVisibleMotion`). Reduce Motion keeps every icon still.
- **Toolbar.** The toolbar activity mark stays still; only step rows move.

To add a tool: add a case to `HelixStepKind`, its mapping in `of`, and one art line in `StepIcons.swift`.
