# roborev's review prompts, verbatim

Copied unchanged from <https://github.com/kenn-io/roborev> at commit `866f157`, under the MIT license in `LICENSE`.
Reference material, not Red Pen code.

- `templates/`: Go text templates (`internal/prompt/templates/`) that roborev assembles into a review prompt.
  `prompt_sections.md.gotmpl` holds the shared sections; `default_*` are the stock prompts (review, range, dirty,
  security, design review, test value, lookahead, address); `claude-code_review`, `codex_review` and `gemini_review`
  are per-agent variants; `assembled_*` compose the sections. They are templates, so they contain `{{ ... }}` actions,
  not final text. How they are filled in lives in `internal/prompt/*.go` upstream, which is not copied.
- `analyze/`: the one-shot analysis prompts (`internal/prompt/analyze/*.txt`): API design, architecture, complexity,
  dead code, duplication, refactor, security.
- `skills/`: roborev's agent skills (`skills/*.md`): design review, fix, respond, snooze.
