---
name: gutcheck
description: Ask the Jev model fast, cheap, structured questions (choice, score, yes/no) from the shell using the gutcheck CLI. Use for classification, routing, rating or yes/no judgments where all possible answers are known up front.
---

# gutcheck

`gutcheck` asks Jev, a fast and cheap model, one structured question about some input text (the "state") and prints the answer.

## When to use it

Use it for quick judgments where every possible answer can be listed up front: classify a ticket, route a message, rate severity, decide yes or no.

Don't use it for open-ended generation or anything that needs a free-text answer.

## Commands

Every command takes the question as its first argument and the state from `--state` or stdin.

- `gutcheck ask choice QUESTION -o KEY...` picks one option. Repeat `-o` (1-255 times). An option is a bare key (`-o billing`) or a key and description (`-o billing="Payments and refunds"`). The first `=` separates the key from its description; later `=` characters belong to the description. Empty or duplicate keys are usage errors.

  ```bash
  gutcheck ask choice "Which team owns this?" -o billing="Payments and refunds" -o platform -o other < ticket.txt
  ```

- `gutcheck ask score QUESTION -l LEVEL...` places the input on an ordered rubric. Repeat `-l` (1-10 times), lowest level first.

  ```bash
  gutcheck ask score "How frustrated is the customer?" -l Calm -l Annoyed -l Angry < message.txt
  ```

- `gutcheck ask noul QUESTION` estimates the probability that a statement is true. Optional: `--true "what counts as yes"`, `--false "what counts as no"`, `--boolean` and `--threshold`.

  ```bash
  gutcheck ask noul "The message is urgent" --state "Production is down"
  ```

## Passing state

An explicit `--state "text"` takes precedence and leaves stdin unread. Without `--state`, the state is read from stdin; with neither, the command fails.

For files, prefer stdin (`gutcheck ask noul "..." < file.txt`, or `git diff | gutcheck ask ...`). `--state "$(cat file)"` works only with the quotes: an unquoted `$(...)` is split by the shell into separate arguments. Arguments also have a length limit, so large inputs belong on stdin.

## Reading results

The output is the plain answer: the option key for `choice`, the number for `score`, the probability for `noul`. Plain numbers are ordinary decimals rounded to at most three places, with trailing zeros removed.

- `noul --boolean` prints `true` only when the unrounded probability is strictly greater than `--threshold` (default `0.5`), otherwise `false`. `--threshold 0-1` requires `--boolean`.
- `--json` prints the full answer without display rounding. It conflicts with `--boolean`.

Common operations need no JSON parsing. Exit codes are `0` for success and `1` for an error, whatever the answer is. Check the command's status, then compare its printed result:

```bash
if [ "$(gutcheck ask noul "Production is affected" --boolean --threshold 0.9 < report.txt)" = true ]; then page_oncall; fi
```

## Writing good questions

- Keep each question about one thing. Combine results yourself.
- Add an "other" option to `choice` questions when the list may not cover every input.
- Order `score` levels from low to high. Levels are numbered from `0` in flag order, and the result is the probability-weighted average, so it may be fractional.
- Use `choice` when the result should be one named category.

## Setup

An API key must be available: set `TYPESAFE_API_KEY`, or ask the user to run `gutcheck auth login` to store it in the macOS Keychain (it prompts for the key, so don't run it yourself). `gutcheck auth status` shows where the key comes from and whether it works. `gutcheck auth validate` checks it quietly.
