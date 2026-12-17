---
name: redpen
description: Run live code reviews (Local Changes) and interactive Plan Reviews with the user in Red Pen Native over MCP or the `redpen` CLI. Use when you've finished a change or written a plan/spec for the user to review, when the user mentions Red Pen, review notes, plan review, or a round of feedback, or asks you to wait for their review.
---

<!-- From Red Pen Native {version}. `redpen skill install` updates it. -->

# Live Code & Plan Review with Red Pen Native

Red Pen Native lets the user review your local git branch (**Local Changes**) and your written Markdown plans (**Plan Review**) live, side-by-side with you. Prefer the **Red Pen MCP server** (`redpen mcp`) when its tools are available; fall back to the `redpen` CLI otherwise.

## Connecting the MCP server

If the `redpen` MCP tools (`open_local`, `wait_for_round`, `open_plan`, `wait_for_plan_review`, …) are not loaded yet:

```sh
claude mcp add redpen -- "/Applications/Red Pen.app/Contents/Helpers/redpen" mcp
```

Or run `redpen doctor` to verify your CLI link, skills, database, and MCP handshake. To auto-open Claude Code plans on `ExitPlanMode`, run `redpen hook install`.

## 1. Live Local Code Review (Local Changes)

### Over MCP (preferred)

1. **Open the branch live:** Call `open_local` with the clone's absolute path (or `.`) so Red Pen Native focuses it.
2. **Optional guided tour:** For non-trivial changes, call `start_tour` so the user gets a narrative walkthrough + optional flow diagram.
3. **Wait for a round:** Call `wait_for_round` (`folder: "."`, `timeout: 90`, max `110`). Red Pen Native displays an **`Agent listening`** pill while you wait. If it times out, call `wait_for_round` again.
4. **Address every note in the round:**
   - Fix the code, then call `add_note` with `reply_to: <id>` explaining what changed, and `resolve_note` (`id: <id>`).
   - If you disagree or need a decision, reply with `add_note(reply_to: <id>)` and leave it open.
5. **Loop until `Looks Good`:** Call `wait_for_round` again. When the verdict is `Looks Good`, answer any remaining notes and stop polling.

### Over CLI (fallback)

1. `redpen open .` — focus the clone in Red Pen Native.
2. Start `redpen poll .` in the background (it also shows **`Agent listening`** in the app). Exit codes: `0` feedback, `3` looks good (stop), `2` timed out, `1` error.
3. For each note `#<id>`: fix it, then `redpen reply . <id> "What you changed"` and `redpen resolve <id>`. Leave open anything you disagree with.
4. Run `redpen poll .` again.

## 2. Live Plan Review

Use Plan Review to get structured, inline feedback and explicit approval on a plan or design doc before writing code.

### Over MCP (preferred)

1. **Open the plan live:** Call `open_plan` with `title` and either `file` (e.g. `PLAN.md`) or `markdown` (inline text). Red Pen Native opens it immediately in the **Plans** section.
2. **Pin open questions (optional):** Call `add_plan_note` with `quote` (or `line`), `body`, and optional `options` (plus `multi_select: true`) for clickable multiple-choice questions right on the plan.
3. **Wait for review:** Call `wait_for_plan_review` (`id`, `timeout: 90`, max `110`). Red Pen Native shows **`Agent listening`** on the plan. The user can highlight text to comment, suggest replacements (`Replace with:`), or mark deletions, answer multiple-choice pills, and submit a round.
4. **Iterate:**
   - Update the plan with `update_plan` (preserving notes and bumping the revision), or edit the file on disk and call `update_plan`.
   - Reply to each note with `reply_plan_note` (and `resolve: true` when addressed).
   - Call `wait_for_plan_review` again until the user clicks **Approve**.

### Over CLI (fallback)

- `redpen plan PLAN.md --wait --json` opens `PLAN.md` in Red Pen Native and blocks until the user submits a round or approves, printing structured JSON on stdout.

## Rules

- Answer every note in a round, even in one line. The user reads your replies under their notes.
- Resolve only what you fixed or updated. Leave open anything that still needs a decision.
- A round is handed over once. If you missed one, call `notes` (`redpen notes .`) or `list_plan_notes`.
- Inks: `wrong` (real bug/blocker), `consider` (suggestion/improvement), `note` (question/context), `house` (lasting team knowledge).
