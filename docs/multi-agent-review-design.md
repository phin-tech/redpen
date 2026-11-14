# Multi-agent review: design draft

Status: draft for discussion; nothing is built. Prior art: [agentrun-code-review.md](agentrun-code-review.md),
[review-prompt-comparison.md](review-prompt-comparison.md), and the verbatim prompts beside them.

## Goal

A "Review this pull request" action that runs several independent reviewers over a pull request, each on a provider
and model you choose, then merges what they find into ordinary Red Pen notes that you read, keep, edit or resolve.
Red Pen never posts the result on the forge (as today: you promote a note or post a draft yourself).

## What Red Pen already has (read from the code)

- An Agent is a program: `typecase_agent::AgentKind` is `Claude`, `Pi`, `Omp`, `Pig` or `Acp` (an `AcpAgent` is a
  command such as `gemini --acp`). `redpen_core::Settings.agent` picks one for the Agent panel.
- A model and effort are chosen per agent kind: `Settings::chosen(agent) -> Chosen { model, effort }`, kept in the
  settings file by the agent's name. A model can be `provider/model` (`Chosen`'s `provider_of`), which is how a
  harness like Pi names a provider.
- A conversation has a `Session { id, begun }`; Red Pen keeps one conversation per pull request.
- The agent's tools come from `redpen_mcp` (or the `redpen` command): `diff`, `search`, `files`, `read_file`,
  `definitions`, `checks`, `notes`, `note`, `suggest`. Notes are the output channel; they carry a kind
  (`wrong`, `consider`, `note`, `house`) and a place in the diff.
- `redpen_core::agent::prompt(command)` is the one system prompt. It is an assistant prompt, with no review
  procedure, severity bar, never-flag list or verify step.

## Proposed shape

1. **A reviewer is a named profile**, kept in the settings file next to `agent`:

   ```toml
   [[reviewer]]
   name = "contracts"          # also the lens the reviewer is given
   agent = "pi"                # AgentKind, or an [acp] choice
   model = "openrouter/anthropic/claude-sonnet-4.5"   # provider/model, as Chosen holds it
   effort = "high"
   depth = "deep"              # deep ~90 tool calls, quick ~30 (AgentRun's split)
   ```

   Different reviewers can use different providers, so a cheap model can do the quick lenses and a stronger one the
   deep ones. A reviewer with no `model` uses what `chosen(agent)` already holds. A starter set (two quick, two deep,
   one per lens below) is written the first time, so the feature works before any setup.

2. **Lenses.** One prompt each, taken from the prior art and kept short: contracts and callers; concurrency and state;
   removed behavior (the invariant each deleted line enforced); security and untrusted input; tests (would they pass if
   the behavior broke). Every reviewer also gets the same shared bar: a concrete failure, a changed line, a reachable
   scenario, a do-not-report list, impact-based severity.

3. **Fan out.** One run per reviewer, in parallel, each in its own `Session`, each given only the read tools
   (`diff`, `search`, `files`, `read_file`, `definitions`, `checks`, `notes`) and no `note`, `suggest` or `draft_reply`.
   A reviewer answers with one JSON block, never a note:

   ```json
   { "findings": [ { "path": "", "start": 0, "end": 0, "priority": "P1", "title": "",
                     "failure": "", "evidence": "<quoted lines>", "fix": "" } ] }
   ```

   A reviewer that fails or returns no JSON counts as no answer; the run says which and carries on.

4. **Merge and verify (in Red Pen, not a model).** Group by path, start lines within 10, and the same failure; keep the
   one quoting the most lines at the highest priority any reviewer gave it; count how many reviewers raised it. Then one
   verify pass (a model call, or Red Pen reading the cited lines itself): drop a finding only on a quoted line that
   contradicts the failure, or over the cap. Rank by priority, then by reviewers agreeing. Cap the total.

5. **Write notes.** Each surviving finding becomes a note of the matching kind (`wrong` for P0/P1 with a reachable
   scenario, `consider` otherwise) with a fingerprint (path, a hash of the failure's first sentence). On a later run,
   a note you resolved or replied to with a dismissal is not written again, and only new head commits are re-reviewed.
   That uses state Red Pen already keeps.

6. **Spend control.** A cost and call cap per run and per reviewer, shown before it starts ("5 reviewers, about
   N calls"), and a stop button. Parallelism is bounded (for example 3 at once) so a laptop and a rate limit survive.

## Open questions (not yet checked in the code)

- Can `typecase_agent` run several agent processes at once for one pull request, each with its own `Session`, or does
  the Agent panel assume one conversation at a time? This decides whether fan-out is a thin layer or needs new parts
  in Typecase.
- How is a final JSON answer captured from each kind of agent (Claude, Pi, an ACP agent)? Streaming into the panel
  is not the same as returning a value to a caller.
- Can a reviewer be given a restricted tool set per run (read tools only)? If the MCP server serves one fixed list,
  a per-run allowlist is needed so a reviewer cannot write notes.
- Where does cost come from for each provider? Some harnesses report tokens, some nothing; "unknown" should show as
  unknown, as AgentRun does, not as zero.
- Does Local Changes review (no forge, no pull request) use the same machinery? It should, with `diff` over the
  branch, but the fingerprint and re-review rules differ.
- Is the verify pass a model call, or code reading the cited lines? Code is cheaper and cannot be talked out of it;
  a model catches a failure the cited lines don't show. AgentRun uses the agent itself, capped at 8 calls.

## Suggested order

1. Tighten `agent::prompt` with the shared bar and never-flag list (prompt text only).
2. Reviewer profiles in settings, with the starter set and no fan-out: run one reviewer through the existing panel.
3. Fan-out, JSON capture, merge, and notes from findings.
4. Fingerprints and re-review of only what a push changed.
5. Cost and call caps, and the pre-run estimate.
