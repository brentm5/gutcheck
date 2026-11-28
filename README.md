# gutcheck

A small command-line tool for asking [TypeSafe's](https://typesafe.ai/) **Jev** model quick, structured questions. It can also run as an MCP server over stdio.

`gutcheck` is an independent project and isn't affiliated with TypeSafe.

Most LLMs return free text that you then have to parse. Jev instead takes some input text and a typed question with every possible answer defined up front, and it returns a structured answer: a selected option, a score, or a probability. It is fast and cheap, and its output is predictable.

`gutcheck` puts a thin interface over Jev for two audiences:

- **Scripts and automation** that need a small judgment, such as "is this log line an error?" or "which team owns this ticket?"
- **Other agents** that want to hand off simple decisions to a cheaper, faster model.

> **Status:** early design. Specs and decisions live in [`docs/`](docs/).

## API key

`gutcheck` reads your TypeSafe API key from `TYPESAFE_API_KEY`, or, on macOS, from the Keychain. Store it there once and leave the environment variable unset:

```bash
gutcheck auth login     # hidden prompt, or: pbpaste | gutcheck auth login
gutcheck auth status    # => source: keychain, valid: yes
gutcheck auth logout
```

The variable wins when both are set. See [`docs/configuration.md`](docs/configuration.md#api-key).

## Agent skill

`gutcheck skill` prints a skill that teaches an agent how to call `gutcheck`. The skill is embedded in the binary, so it always matches the installed version. Read it into context, or save it as an installed skill:

```bash
mkdir -p ~/.claude/skills/gutcheck
gutcheck skill > ~/.claude/skills/gutcheck/SKILL.md
```

Or install it as a Claude Code plugin from this repo:

```text
/plugin marketplace add brentm5/gutcheck
/plugin install gutcheck@gutcheck
```

The plugin needs `gutcheck` on your `PATH`. See [`docs/agent-skill.md`](docs/agent-skill.md).

## License

[Apache License 2.0](LICENSE).
