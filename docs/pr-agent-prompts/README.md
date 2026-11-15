# PR-Agent's review prompts, verbatim

Copied unchanged from <https://github.com/The-PR-Agent/pr-agent> (`pr_agent/settings/`) at commit `1b19ab2`, under the MIT
license in `LICENSE`. Reference material, not Red Pen code. The files are TOML with Jinja templates: `system` and
`user` prompt strings with `{{ ... }}` placeholders and, in the review prompt, a YAML output schema.

- `pr_reviewer_prompts.toml`: the `/review` prompt.
- `code_suggestions/`: the `/improve` prompts, including its self-reflection pass that scores suggestions.
- `pr_evaluate_prompt_response.toml`: a second model call that evaluates an earlier response.
- `pr_questions_prompts.toml`, `pr_line_questions_prompts.toml`: questions about a PR, or about selected lines.
- `pr_description_prompts.toml`: PR title and description generation.
- `prompt_fragments.toml`: shared fragments.

Not copied: `configuration.toml`, translations, docs-help, changelog and label prompts.
