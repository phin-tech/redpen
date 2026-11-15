# AgentRun's code-review prompts, verbatim

Copied unchanged from <https://github.com/Parcha-ai/agentrun>, `packages/serve/templates/code-review/`, at commit
`5a732e0` (template version 0.4.0), under the Apache-2.0 license in `LICENSE`. They are reference material, not Red Pen
code. How they fit together is in [../agentrun-code-review.md](../agentrun-code-review.md).

- `agent.md`: the agent's definition and its system prompt (trigger, tools, pins, budget).
- `skills/review/SKILL.md`: the orchestrating agent's steps (facts, checkout, eight reviewers, merge, post).
- `skills/review/REVIEWER.md`: the quick reviewer's prompt. `DEEP.md`: the deep reviewer's.
- `skills/review/findings.schema.json`: the JSON each reviewer answers in.
- `rules/CODEREVIEW.md`: the checklist, priority bar, never-flag list and limits every reviewer reads.

`agent.md` still lists a `get_repository_tree` GitHub tool that GitHub's hosted MCP server does not have.
