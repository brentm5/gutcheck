use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

mod cli;
mod mcp;
mod output;

use cli::{AskCommand, AuthCommand, Cli, Command, McpCommand};

use gutcheck::api::{Answer, ChoiceCriteria, NoulCriteria, Question};
use gutcheck::auth::{API_KEY_VAR, STATUS_NO_KEY, find, is_rejection, status_line};
use gutcheck::{
    Client, Error, KeyStore, MAX_BODY_BYTES, Overrides, Settings, check_body_size, resolve_api_key,
};
use serde_json::Value;
use tokio::io::AsyncReadExt;

/// The agent skill printed by `gutcheck skill`. See `docs/agent-skill.md`.
const SKILL: &str = include_str!("../skills/gutcheck/SKILL.md");

fn main() -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: could not start the async runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    run_without_waiting_for_blocking_work(runtime, cli_main())
}

/// Runs `future`, then shuts down without waiting for blocking tasks. A DNS lookup
/// runs on one and can't be cancelled, and waiting for it at exit would let the
/// process outlive `--timeout`.
fn run_without_waiting_for_blocking_work<T>(
    runtime: tokio::runtime::Runtime,
    future: impl Future<Output = T>,
) -> T {
    let output = runtime.block_on(future);
    runtime.shutdown_background();
    output
}

async fn cli_main() -> ExitCode {
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    let cli = match Cli::embedded_outcome(&argv) {
        usage_rs::embedded::Outcome::Parsed(cli) => cli,
        usage_rs::embedded::Outcome::Exit(exit) => {
            let result = if exit.stderr {
                let text = if exit.code == 0 {
                    None
                } else {
                    usage_error_line(&argv, &exit.text)
                };
                write_output(io::stderr(), &text.unwrap_or(exit.text))
            } else {
                write_output(io::stdout(), &exit.text)
            };
            if let Err(error) = result {
                eprintln!("error: {error}");
                return ExitCode::FAILURE;
            }
            // The parser's default usage-error status is 2; gutcheck uses 1 for every error.
            return if exit.code == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
    };

    let verbose = cli.global.verbose;
    match run(cli, verbose).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            if verbose && let Some(details) = error.http_details() {
                eprintln!("HTTP status: {}", details.status);
                eprintln!("response body: {}", details.body);
            }
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli, verbose: bool) -> Result<ExitCode, Error> {
    // The skill and the completion scripts need no settings or API key, so they
    // work with no config at all, and from a shell's startup file.
    let printed: Option<Cow<'_, str>> = match &cli.command {
        Command::Skill(_) => Some(SKILL.into()),
        Command::Completion(args) => Some(args.script().into()),
        _ => None,
    };
    if let Some(text) = printed {
        return write_output(io::stdout(), &text).map(|()| ExitCode::SUCCESS);
    }
    // Storing and removing the key need no settings, so a broken config can't
    // stop someone from fixing their login.
    if let Command::Auth(cli::AuthArgs { command }) = &cli.command {
        match command {
            AuthCommand::Login(_) => {
                KeyStore::system()?.login(&read_login_key()?)?;
                return Ok(ExitCode::SUCCESS);
            }
            AuthCommand::Logout(_) => {
                KeyStore::system()?.logout()?;
                return Ok(ExitCode::SUCCESS);
            }
            AuthCommand::Status(_) | AuthCommand::Validate(_) => {}
        }
    }
    let settings = Settings::load(
        cli.global.config.as_deref(),
        Overrides {
            model: cli.global.model,
            timeout: cli.global.timeout.map(|timeout| timeout.0),
        },
    )?;

    // `auth status` can fail with only its line on stdout, so it picks its own exit code.
    if let Command::Auth(cli::AuthArgs {
        command: AuthCommand::Status(_),
    }) = cli.command
    {
        return auth_status(&settings).await;
    }

    let result = match cli.command {
        Command::Ask(cli::AskArgs {
            command: AskCommand::Choice(args),
        }) => {
            let criteria = choice_criteria(args.options)?;
            let question = Question::choice(args.question, criteria);
            let answer = ask(&settings, args.state, question).await?;
            let output = if args.json {
                answer_json(&answer)?
            } else {
                answer.choice().ok_or_else(wrong_answer_type)?.to_owned()
            };
            print_line(&output)
        }
        Command::Ask(cli::AskArgs {
            command: AskCommand::Score(args),
        }) => {
            let question = Question::score(args.question, args.levels);
            let answer = ask(&settings, args.state, question).await?;
            let output = if args.json {
                answer_json(&answer)?
            } else {
                output::number_text(answer.score().ok_or_else(wrong_answer_type)?)
            };
            print_line(&output)
        }
        Command::Ask(cli::AskArgs {
            command: AskCommand::Noul(args),
        }) => {
            let criteria = NoulCriteria {
                if_true: args.if_true.map(Value::from),
                if_false: args.if_false.map(Value::from),
            };
            let question = Question::noul(args.question, criteria);
            let answer = ask(&settings, args.state, question).await?;
            let output = if args.json {
                answer_json(&answer)?
            } else {
                let probability = answer.probability().ok_or_else(wrong_answer_type)?;
                if args.boolean {
                    let threshold = args
                        .threshold
                        .expect("--boolean supplies a threshold through default_if");
                    boolean_text(probability, threshold.0)
                } else {
                    output::number_text(probability)
                }
            };
            print_line(&output)
        }
        Command::Auth(cli::AuthArgs {
            command: AuthCommand::Validate(_),
        }) => {
            let client = Client::new(&settings, &resolve_api_key()?.0)?;
            client.validate_auth().await
        }
        Command::Auth(cli::AuthArgs {
            command: AuthCommand::Login(_) | AuthCommand::Logout(_) | AuthCommand::Status(_),
        })
        | Command::Skill(_)
        | Command::Completion(_) => unreachable!("handled before the commands that need a client"),
        Command::Mcp(cli::McpArgs {
            command: McpCommand::Serve(_),
        }) => {
            // The key is read once, here: agents never see or send it.
            let client = Client::new(&settings, &resolve_api_key()?.0)?;
            mcp::serve(mcp::Server::new(client, verbose)).await
        }
    };
    result.map(|()| ExitCode::SUCCESS)
}

/// `gutcheck auth status`: where the key comes from, and whether the API accepts
/// it. Only a valid key exits 0. A rejected key or no key is an answer, printed on
/// stdout with exit 1; a failed check is an error as well. See `docs/cli-interface.md`.
async fn auth_status(settings: &Settings) -> Result<ExitCode, Error> {
    let Some((key, source)) = find(std::env::var_os(API_KEY_VAR), KeyStore::system)? else {
        print_line(STATUS_NO_KEY)?;
        return Ok(ExitCode::FAILURE);
    };
    let check = Client::new(settings, &key)?.validate_auth().await;
    print_line(&status_line(source, &check))?;
    match check {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(error) if !is_rejection(&error) => Err(error),
        Err(_) => Ok(ExitCode::FAILURE),
    }
}

/// The most `auth login` reads from stdin; a key is far shorter.
const MAX_LOGIN_LINE: u64 = 1 << 16;

/// The key for `auth login`: a hidden prompt on a terminal, otherwise one line
/// of stdin. There is no flag for it, so it stays out of argv and shell history.
fn read_login_key() -> Result<String, Error> {
    let read_error = |e: io::Error| Error::Usage(format!("could not read the API key: {e}"));
    if io::stdin().is_terminal() {
        return rpassword::prompt_password("TypeSafe API key: ").map_err(read_error);
    }
    let mut line = String::new();
    let limited = std::io::Read::take(io::stdin().lock(), MAX_LOGIN_LINE);
    std::io::BufRead::read_line(&mut io::BufReader::new(limited), &mut line).map_err(read_error)?;
    Ok(line)
}

/// The shared steps of every `ask` subcommand: read the state, then send the
/// one question. See `docs/cli-interface.md`.
async fn ask(
    settings: &Settings,
    state: Option<String>,
    question: Question,
) -> Result<Answer, Error> {
    let client = Client::new(settings, &resolve_api_key()?.0)?;
    // The timeout covers the whole command, so it includes waiting on stdin.
    let deadline = client.deadline();
    let state = client.within(deadline, read_state(state)).await?;
    client.ask_question(state.into(), question, deadline).await
}

/// Builds `choice` criteria in flag order. A key may appear only once, whether
/// bare or with a description. See `docs/cli-interface.md`.
fn choice_criteria(options: Vec<cli::ChoiceOption>) -> Result<ChoiceCriteria, Error> {
    let mut seen = HashSet::new();
    let mut criteria = Vec::with_capacity(options.len());
    for option in options {
        if !seen.insert(option.key.clone()) {
            return Err(Error::Usage(format!(
                "duplicate option key {:?}: each -o key may be given only once",
                option.key
            )));
        }
        criteria.push((
            option.key,
            option.description.map_or(Value::Null, Value::from),
        ));
    }
    Ok(ChoiceCriteria(criteria))
}

/// The client only returns an answer of the question's type, so this is a bug.
fn wrong_answer_type() -> Error {
    Error::Internal("the answer does not match the question type".to_owned())
}

/// The one-line `error: ...` message for a command line the parser rejected, or
/// `None` when the parser's response isn't an error message, like the help shown
/// when a command or subcommand is missing. See `docs/output-and-exit-codes.md`.
///
/// The parser's own rendering is coloured on a terminal and ends with a footer:
/// a usage block for errors about the command line's shape, then a pointer to
/// `--help`. So this takes the error for the same words, renders it without
/// colour, and cuts that footer by its fixed structure. The usage line comes from
/// the spec and is the last thing before the pointer, so the last usage heading
/// is it, whatever the user typed. All whitespace runs, including line breaks in
/// an argument and between listed items, then become single spaces.
fn usage_error_line(argv: &[OsString], parser_text: &str) -> Option<String> {
    let words: Vec<&OsStr> = argv.iter().map(OsString::as_os_str).collect();
    // The same words failed to parse a moment ago, so this always fails too.
    // Should it not, the parser's own text still goes out on one line.
    let Err(error) = Cli::parse_from(&words) else {
        return Some(one_line(parser_text));
    };
    let with_usage = match error {
        usage_rs::Error::Help { .. }
        | usage_rs::Error::HelpAll { .. }
        | usage_rs::Error::MissingArgsHelp { .. }
        | usage_rs::Error::MissingSubcommand
        | usage_rs::Error::Version { .. } => return None,
        // The errors about a single value, which the parser renders without a
        // usage block.
        usage_rs::Error::MissingFlagValue { .. }
        | usage_rs::Error::InvalidChoice { .. }
        | usage_rs::Error::InvalidValue(_)
        | usage_rs::Error::VarTooFew { .. }
        | usage_rs::Error::VarTooMany { .. }
        | usage_rs::Error::TooDeep
        | usage_rs::Error::UnknownEnv(_) => false,
        _ => true,
    };
    let rendered = usage_rs::render_failure_plain(Cli::spec(), &words, &error);
    let mut message = rendered.strip_suffix(HELP_POINTER).unwrap_or(&rendered);
    if with_usage && let Some(at) = message.rfind(USAGE_HEADING) {
        message = &message[..at];
    }
    Some(one_line(message))
}

/// The end of every error the parser renders.
const HELP_POINTER: &str = "\nFor more information, try '--help'.\n";

/// The start of the parser's usage block, after a blank line.
const USAGE_HEADING: &str = "\n\nUsage: ";

/// `text` with each whitespace run replaced by one space, as one line.
fn one_line(text: &str) -> String {
    let mut line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.push('\n');
    line
}

/// Picks the state from `--state` or stdin. See `docs/cli-interface.md`.
async fn read_state(flag: Option<String>) -> Result<String, Error> {
    match flag {
        Some(state) => Ok(state),
        None if !io::stdin().is_terminal() => {
            // One byte past the limit is enough to know it's too large.
            let limit = MAX_BODY_BYTES as u64 + 1;
            let mut bytes = Vec::new();
            tokio::io::stdin()
                .take(limit)
                .read_to_end(&mut bytes)
                .await
                .map_err(|e| Error::Usage(format!("could not read stdin: {e}")))?;
            if bytes.is_empty() {
                return Err(no_state());
            }
            check_body_size(bytes.len())?;
            String::from_utf8(bytes)
                .map_err(|_| Error::Usage("stdin is not valid UTF-8".to_owned()))
        }
        None => Err(no_state()),
    }
}

fn no_state() -> Error {
    Error::Usage("no state given: pass --state or pipe it to stdin".to_owned())
}

/// `true` if the unrounded probability exceeds `threshold`, otherwise `false`.
fn boolean_text(probability: f64, threshold: f64) -> String {
    (probability > threshold).to_string()
}

fn answer_json(answer: &Answer) -> Result<String, Error> {
    serde_json::to_string(answer)
        .map_err(|e| Error::Output(format!("could not encode the output: {e}")))
}

fn print_line(line: &str) -> Result<(), Error> {
    write_output(io::stdout(), &format!("{line}\n"))
}

fn write_output(mut stream: impl Write, text: &str) -> Result<(), Error> {
    stream
        .write_all(text.as_bytes())
        .map_err(|e| Error::Output(format!("could not write the output: {e}")))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::SKILL;
    use crate::cli::Cli;

    #[test]
    fn skill_frontmatter_is_yaml_with_name_and_description() {
        let rest = SKILL
            .strip_prefix("---\n")
            .expect("starts with frontmatter");
        let (frontmatter, body) = rest.split_once("\n---\n").expect("frontmatter is closed");
        let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(frontmatter).unwrap();
        assert_eq!(value["name"], "gutcheck");
        assert!(!value["description"].as_str().unwrap().is_empty());
        assert!(body.starts_with("\n# gutcheck\n"));
    }

    /// Every flag and command the skill names must exist in the generated spec,
    /// so the skill can't drift from the CLI.
    #[test]
    fn skill_flags_and_commands_exist_in_the_usage_spec() {
        let spec = Cli::to_kdl();
        let mut flags = std::collections::BTreeSet::new();
        for word in SKILL.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
            if word
                .strip_prefix("--")
                .is_some_and(|name| name.starts_with(|c: char| c.is_ascii_alphabetic()))
            {
                flags.insert(word);
            }
        }
        assert!(flags.contains("--state") && flags.contains("--threshold"));
        for flag in flags {
            let declared = spec.lines().any(|line| {
                // The flag's names come before its first property: `flag "-o --option" help=...`.
                line.trim_start().strip_prefix("flag ").is_some_and(|rest| {
                    let names = rest.split(" help=").next().unwrap_or(rest);
                    names.trim_matches('"').split(' ').any(|name| name == flag)
                })
            });
            assert!(declared, "the skill mentions {flag}, which the spec lacks");
        }
        for command in [
            "ask choice",
            "ask score",
            "ask noul",
            "auth login",
            "auth status",
            "auth validate",
        ] {
            let last = command.split(' ').next_back().unwrap();
            assert!(
                spec.contains(&format!("cmd {last} ")),
                "the skill mentions `gutcheck {command}`, which the spec lacks"
            );
        }
        for short in ["-o", "-l"] {
            assert!(spec.contains(&format!("\"{short} ")), "{short} missing");
        }
    }
    use std::time::Instant;

    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::leans_true(0.6, 0.5, "true")]
    #[case::leans_false(0.4, 0.5, "false")]
    #[case::exact_middle_at_the_default(0.5, 0.5, "false")]
    #[case::on_the_cutoff(0.9, 0.9, "false")]
    #[case::below_a_high_cutoff(0.89, 0.9, "false")]
    #[case::above_a_low_cutoff(0.02, 0.01, "true")]
    #[case::below_a_low_cutoff(0.005, 0.01, "false")]
    #[case::zero_at_zero_cutoff(0.0, 0.0, "false")]
    #[case::one_at_one_cutoff(1.0, 1.0, "false")]
    #[case::top_cutoff_needs_certainty(0.999, 1.0, "false")]
    fn boolean_text_compares_with_the_cutoff(
        #[case] probability: f64,
        #[case] threshold: f64,
        #[case] expected: &str,
    ) {
        assert_eq!(boolean_text(probability, threshold), expected);
    }

    #[rstest]
    #[case::hint_dropped(
        &["ask", "choice", "Q", "-o", "=x"],
        Some("error: invalid value '=x' for '--option': option key must not be empty\n")
    )]
    #[case::list_joined(
        &["ask", "choice", "Q"],
        Some("error: the following required arguments were not provided: --option\n")
    )]
    #[case::blank_line_in_a_value(
        &["ask", "choice", "Q", "-o", "=a\n\nb"],
        Some("error: invalid value '=a b' for '--option': option key must not be empty\n")
    )]
    #[case::usage_heading_in_a_value(
        &["ask", "choice", "Q", "--bogus\n\nUsage: x"],
        Some("error: unexpected argument '--bogus Usage: x' found tip: to pass '--bogus Usage: x' as a value, use '-- --bogus Usage: x'\n")
    )]
    #[case::missing_command_help(&["ask"], None)]
    #[case::requested_help(&["ask", "choice", "--help"], None)]
    fn usage_errors_become_one_line(#[case] args: &[&str], #[case] expected: Option<&str>) {
        let argv: Vec<OsString> = args.iter().map(OsString::from).collect();
        assert_eq!(usage_error_line(&argv, "parser text").as_deref(), expected);
    }

    #[test]
    fn a_command_line_that_parses_keeps_the_parser_text_on_one_line() {
        let argv: Vec<OsString> = ["ask", "choice", "Q", "-o", "a"].map(OsString::from).into();
        assert_eq!(
            usage_error_line(&argv, "error: a\n\nb\n").as_deref(),
            Some("error: a b\n")
        );
    }

    #[test]
    fn exit_does_not_wait_for_blocking_work() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let start = Instant::now();

        run_without_waiting_for_blocking_work(runtime, async {
            tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_secs(30)));
            tokio::task::yield_now().await;
        });

        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
