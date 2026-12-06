# Agent skill

> **Status:** draft.

`gutcheck skill` prints an agent skill (Markdown) that teaches an agent how to use `gutcheck`. An agent can run it to load the instructions into its context on demand, or you can save the output as an installed skill.

```bash
# Read into context: an agent runs this when it needs to use gutcheck
gutcheck skill

# Install as a Claude Code skill
mkdir -p ~/.claude/skills/gutcheck
gutcheck skill > ~/.claude/skills/gutcheck/SKILL.md
```

## Why

- **Agents need to know the tool exists and how to use it.** A skill is the standard way to give them that context without pasting docs into every prompt.
- **The skill always matches the installed version.** It is embedded in the binary, so the flags it describes are the flags that binary supports. A skill copied from a repo can fall behind the CLI.
- **No extra install step.** Anyone who has the CLI already has the skill.

## How it differs from TypeSafe's skill

TypeSafe publishes its own [agent skill](https://docs.typesafe.ai/agent-skill.md) (`typesafe-ai/skills`). That skill teaches an agent to **write code** against the TypeSafe API and SDKs. The `gutcheck` skill teaches an agent to **call the `gutcheck` CLI** from a shell to get a quick decision. The two can be used together.

## Command

`gutcheck skill` only prints the skill to stdout. There is no install command: redirecting the output into an agent's skills directory is enough, and it means `gutcheck` doesn't have to track where each agent keeps its skills.

`gutcheck skill`, like `gutcheck completion`, isn't under a command group (see [`cli-interface.md`](cli-interface.md)).

## CLI only

The skill covers the CLI only. It isn't served over MCP: agents connected through `gutcheck mcp serve` learn everything they need from the `gutcheck_ask` tool's description and input schema (see [`mcp-server.md`](mcp-server.md)).

## Output format

Standard `SKILL.md` format: YAML frontmatter followed by Markdown, so the output works both as text read into context and as an installed skill file.

```markdown
---
name: gutcheck
description: Ask the Jev model fast, cheap, structured questions (choice, score, yes/no) from the shell using the gutcheck CLI. Use for classification, routing, rating or yes/no judgments where all possible answers are known up front.
---

# gutcheck
...
```

## Contents

The skill should stay short. It covers:

1. **When to use Jev:** quick judgments where every possible answer can be listed up front. When not to use it: open-ended generation, or anything that needs a free-text answer.
2. **Commands:** `gutcheck ask choice`, `gutcheck ask score` and `gutcheck ask noul`, with their flags and one example each. Choice options accept a bare key (`-o billing`) or a key and description (`-o billing="Payments and refunds"`). The first `=` separates the key from its description; later `=` characters belong to the description. Empty or duplicate keys are usage errors.
3. **Passing state:** an explicit `--state` takes precedence and leaves stdin unread; otherwise read stdin. Include the quoting caveat for `--state "$(cat file)"`. See [`cli-interface.md`](cli-interface.md).
4. **Reading results:** output is the plain answer (the probability for `noul`, the option key for `choice`, the number for `score`). Plain numbers use ordinary decimals rounded to at most three decimal places, with trailing zeros removed. For `noul`, `--boolean` prints `true` only when the unrounded probability is strictly greater than the optional `--threshold` (default `0.5`), otherwise `false`; `--threshold` requires `--boolean`. `--json` gives the full answer without display rounding and conflicts with `--boolean`. See [`output-and-exit-codes.md`](output-and-exit-codes.md) for the rules. Common operations need no JSON parsing. Exit codes are `0` for success and `1` for an error, whatever the answer is; scripts check the command's status and then compare its printed result.
5. **Writing good questions:** keep each question about one thing, add an "other" option to `choice`, and order `score` levels from low to high. Score levels are numbered from `0` in flag order; the result is the probability-weighted numeric average and may be fractional. Use `choice` when the desired result is one named category.
6. **Setup:** an API key must be available: `TYPESAFE_API_KEY`, or a key stored in the macOS Keychain with `gutcheck auth login` (the user runs it, since it prompts). `gutcheck auth status` shows where the key comes from and whether it works; `gutcheck auth validate` checks it quietly. The skill never asks for the key in a command line.

## Implementation

The skill is the Markdown file `skills/gutcheck/SKILL.md`, embedded in the binary with `include_str!("../skills/gutcheck/SKILL.md")`. `gutcheck skill` prints it unchanged and needs no config or API key. The file lives at the path a Claude Code plugin expects, so the plugin and the binary share one source (see below).

## Claude plugin

The repo is also a [Claude Code plugin](https://code.claude.com/docs/en/plugins) and a one-plugin marketplace, so the skill can be installed without the redirect above:

```text
.claude-plugin/plugin.json        plugin manifest (name gutcheck)
.claude-plugin/marketplace.json   lists the plugin, source "./"
skills/gutcheck/SKILL.md          the skill, also embedded in the binary
```

```bash
/plugin marketplace add brentm5/gutcheck
/plugin install gutcheck@gutcheck
```

- **One source.** The plugin installs `skills/gutcheck/SKILL.md` and `gutcheck skill` prints the same file, so the two can't differ in a given checkout. The tests below run against it.
- **Version skew.** The plugin copy follows the repo version, while `gutcheck skill` always matches the installed binary. If they differ, the binary's output is authoritative. The manifest sets no `version`, so a plugin update follows the commit rather than a number that could drift from `Cargo.toml`.
- **Not an install command.** `gutcheck` still doesn't write into any agent's directory. The plugin only needs the `gutcheck` binary on `PATH`; it doesn't install it.

## Tests

- `gutcheck skill` prints the embedded skill and exits `0` (see [`testing.md`](testing.md)).
- The frontmatter parses as YAML and has `name` and `description`.
- `plugin.json` and `marketplace.json` parse as JSON, the plugin and skill names match, and the marketplace lists the plugin at `./`.
- Every flag and command the skill mentions exists in the generated Usage spec, so the skill can't drift from the CLI.
