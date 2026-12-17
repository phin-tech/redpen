# Red Pen

Pull requests waiting on your review, and yours waiting on others.

A Mac app in SwiftUI and AppKit over a Rust engine. It keeps two lists: the **Review Queue** (pull requests waiting on
your review, with team requests apart) and **Your Pulls** (yours, by whose move it is), from GitHub and Gitea.
[CONTEXT.md](CONTEXT.md) says exactly what each word means, [FEATURES.md](FEATURES.md) what it does, and
[KEYS.md](KEYS.md) its keys.

Download it from [apps.phin.tech](https://apps.phin.tech). To build it, see [DEVELOPMENT.md](DEVELOPMENT.md).

## For agents

The app carries a `redpen` command, which Red Pen › Install the redpen Command puts on your PATH. `redpen skill install` adds the
skill that tells an agent how to have its work reviewed, and `redpen mcp` is the same as a Model Context Protocol
server. For Claude Code:

```sh
claude mcp add redpen -- redpen mcp
```

## Around it

- [extensions/browser](extensions/browser) puts an Open in Red Pen button on GitHub pull requests.
- [extensions/herdr](extensions/herdr) puts what's waiting on you, and reviews, in Herdr.
- [docs/hooks.md](docs/hooks.md): run programs of your own when something happens on a pull request.
