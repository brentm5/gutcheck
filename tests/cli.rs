use std::fs::File;
use std::io::{Read, Write};
use std::process::{Command as StdCommand, Stdio};
use std::time::Duration;

use assert_cmd::Command;
use predicates::prelude::*;
use rstest::rstest;
use serde_json::json;
use tempfile::NamedTempFile;
use wiremock::matchers::{body_partial_json, body_string, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn gutcheck() -> Command {
    Command::cargo_bin("gutcheck").expect("binary should build")
}

/// `gutcheck` with no API key and no home directory, so no config file either.
fn gutcheck_without_setup() -> Command {
    let mut command = gutcheck();
    command
        .env_remove("TYPESAFE_API_KEY")
        .env("HOME", "/nonexistent");
    command
}

/// A config file that points at `server` and doesn't retry.
fn config_for(server: &MockServer) -> NamedTempFile {
    config_with(&format!("base_url = {:?}\nretries = 0", server.uri()))
}

fn config_with(contents: &str) -> NamedTempFile {
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(contents.as_bytes()).unwrap();
    file
}

fn auth_validate(config: &NamedTempFile) -> Command {
    let mut command = gutcheck();
    command
        .args(["auth", "validate", "--config"])
        .arg(config.path())
        .env("TYPESAFE_API_KEY", "test-key");
    command
}

async fn mock_models(server: &MockServer, status: u16, body: &str) {
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer test-key"))
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(server)
        .await;
}

#[test]
fn version_prints_name_and_version() {
    gutcheck()
        .arg("--version")
        .assert()
        .success()
        .stdout(format!("gutcheck {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn skill_prints_the_embedded_skill_and_needs_no_key_or_stdin() {
    let output = gutcheck_without_setup()
        .arg("skill")
        .write_stdin("ignored")
        .assert()
        .success()
        .stderr("")
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(output).unwrap();
    assert_eq!(text, include_str!("../skills/gutcheck/SKILL.md"));
    assert!(text.starts_with("---\nname: gutcheck\n"));
}

#[rstest]
#[case("bash")]
#[case("elvish")]
#[case("fish")]
#[case("nu")]
#[case("powershell")]
#[case("zsh")]
fn completion_prints_a_script_that_calls_gutcheck(#[case] shell: &str) {
    gutcheck_without_setup()
        .args(["completion", shell])
        .assert()
        .success()
        .stderr("")
        .stdout(predicate::str::contains("__complete_word__"))
        .stdout(predicate::str::contains("usage complete-word").not());
}

#[rstest]
#[case::no_shell(&["completion"])]
#[case::unknown_shell(&["completion", "tcsh"])]
#[case::no_install_flag(&["completion", "bash", "--install"])]
fn completion_rejects_other_arguments(#[case] args: &[&str]) {
    gutcheck().args(args).assert().code(1).stdout("");
}

#[test]
fn completion_scripts_get_their_candidates_from_the_binary() {
    gutcheck_without_setup()
        .args([
            "__complete_word__",
            "--shell",
            "fish",
            "--line",
            "gutcheck ask ",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("choice"))
        .stdout(predicate::str::contains("noul"));
}

#[test]
fn skill_takes_no_arguments() {
    gutcheck()
        .args(["skill", "extra"])
        .assert()
        .code(1)
        .stdout("");
}

#[test]
fn no_arguments_prints_help() {
    gutcheck()
        .assert()
        .code(1)
        .stderr(predicate::str::contains("Usage: gutcheck"));
}

#[test]
fn help_goes_to_stdout_and_succeeds() {
    gutcheck()
        .args(["auth", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("validate"));
}

#[test]
fn bad_flag_values_exit_1() {
    gutcheck()
        .args(["auth", "validate", "--timeout", "soon"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains("invalid duration"));
}

#[tokio::test]
async fn auth_validate_succeeds_with_a_working_key() {
    let server = MockServer::start().await;
    mock_models(&server, 200, "{}").await;

    auth_validate(&config_for(&server))
        .assert()
        .success()
        .stdout("")
        .stderr("");
}

#[tokio::test]
async fn global_flags_work_before_the_subcommand() {
    let server = MockServer::start().await;
    mock_models(&server, 200, "{}").await;
    let config = config_for(&server);

    gutcheck()
        .arg("--config")
        .arg(config.path())
        .args(["--timeout", "10s", "--model", "jev-1", "auth", "validate"])
        .env("TYPESAFE_API_KEY", "test-key")
        .assert()
        .success();
}

#[tokio::test]
async fn auth_validate_reports_a_rejected_key() {
    let server = MockServer::start().await;
    mock_models(&server, 401, "secret detail").await;

    auth_validate(&config_for(&server))
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: invalid or missing API key\n");
}

#[tokio::test]
async fn verbose_adds_the_status_and_body() {
    let server = MockServer::start().await;
    mock_models(&server, 401, "secret detail").await;

    auth_validate(&config_for(&server))
        .arg("--verbose")
        .assert()
        .code(1)
        .stdout("")
        .stderr(
            "error: invalid or missing API key\nHTTP status: 401\nresponse body: secret detail\n",
        );
}

#[tokio::test]
async fn auth_validate_retries_temporary_failures() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(529))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    mock_models(&server, 200, "{}").await;

    auth_validate(&config_with(&format!(
        "base_url = {:?}\nretries = 1",
        server.uri()
    )))
    .assert()
    .success();
}

#[tokio::test]
async fn timeout_flag_overrides_the_config_file() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(30)))
        .mount(&server)
        .await;

    auth_validate(&config_for(&server))
        .args(["--timeout", "100ms"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: timed out after 100ms\n");
}

// The cases that need an empty Keychain run only where there is none: on a Mac the
// binary would read the real one. See docs/testing.md.
#[cfg(not(target_os = "macos"))]
#[tokio::test]
async fn missing_or_empty_key_fails_without_a_request() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let config = config_for(&server);

    auth_validate(&config)
        .env_remove("TYPESAFE_API_KEY")
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: no API key: set TYPESAFE_API_KEY\n");

    auth_validate(&config)
        .env("TYPESAFE_API_KEY", "")
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: no API key: set TYPESAFE_API_KEY\n");
}

#[test]
fn missing_config_file_fails() {
    gutcheck()
        .args(["auth", "validate", "--config", "/nonexistent/config.toml"])
        .env("TYPESAFE_API_KEY", "test-key")
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: config file not found: /nonexistent/config.toml\n");
}

#[test]
fn invalid_base_url_fails() {
    auth_validate(&config_with("base_url = \"not a url\""))
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains("base_url"));
}

#[cfg(unix)]
#[test]
fn non_unicode_key_is_reported_as_invalid() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    auth_validate(&config_with(""))
        .env("TYPESAFE_API_KEY", OsStr::from_bytes(b"\xff"))
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: TYPESAFE_API_KEY contains invalid characters\n");
}

const NOUL_SUCCESS: &str = include_str!("fixtures/noul_success.json");
const NOUL_OUTPUT: &str = "0.91\n";

fn ask_noul(config: &NamedTempFile) -> Command {
    let mut command = gutcheck();
    command
        .args(["ask", "noul", "Is it urgent?", "--config"])
        .arg(config.path())
        .env("TYPESAFE_API_KEY", "test-key");
    command
}

/// Answers only a request whose body contains `expected`.
async fn mock_noul(server: &MockServer, expected: serde_json::Value) {
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .and(body_partial_json(expected))
        .respond_with(ResponseTemplate::new(200).set_body_string(NOUL_SUCCESS))
        .expect(1)
        .mount(server)
        .await;
}

/// Answers every request with `status` and `body`.
async fn mock_systemone(server: &MockServer, status: u16, body: &str) {
    Mock::given(path("/v1/systemone"))
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(server)
        .await;
}

/// Fails the test if any request reaches the API.
async fn expect_no_requests(server: &MockServer) {
    Mock::given(path("/v1/systemone"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(server)
        .await;
}

#[tokio::test]
async fn noul_prints_the_answer_for_state_from_the_flag() {
    let server = MockServer::start().await;
    mock_noul(
        &server,
        json!({
            "model": "jev-latest",
            "state": "the input",
            "questions": {"noul": {"type": "noul", "instructions": "Is it urgent?"}}
        }),
    )
    .await;

    ask_noul(&config_for(&server))
        .args(["--state", "the input"])
        .assert()
        .success()
        .stdout(NOUL_OUTPUT)
        .stderr("");
}

#[tokio::test]
async fn noul_reads_state_from_stdin() {
    let server = MockServer::start().await;
    mock_noul(&server, json!({"state": "piped input\n"})).await;

    ask_noul(&config_for(&server))
        .write_stdin("piped input\n")
        .assert()
        .success()
        .stdout(NOUL_OUTPUT);
}

#[tokio::test]
async fn noul_sends_criteria_and_model() {
    let server = MockServer::start().await;
    mock_noul(
        &server,
        json!({
            "model": "jev-1",
            "questions": {"noul": {"criteria": {"true": "Yes", "false": "No"}}}
        }),
    )
    .await;

    ask_noul(&config_for(&server))
        .args(["--state", "text", "--true", "Yes", "--false", "No"])
        .args(["--model", "jev-1"])
        .assert()
        .success();
}

#[tokio::test]
async fn noul_state_flag_takes_precedence_over_stdin() {
    let server = MockServer::start().await;
    mock_noul(&server, json!({"state": "text"})).await;

    ask_noul(&config_for(&server))
        .args(["--state", "text"])
        .write_stdin("piped input")
        .assert()
        .success()
        .stdout(NOUL_OUTPUT)
        .stderr("");
}

#[tokio::test]
async fn noul_rejects_missing_state() {
    let server = MockServer::start().await;
    expect_no_requests(&server).await;

    ask_noul(&config_for(&server))
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: no state given: pass --state or pipe it to stdin\n");
}

#[tokio::test]
async fn noul_leaves_an_empty_state_flag_to_the_api() {
    let server = MockServer::start().await;
    mock_noul(&server, json!({"state": ""})).await;

    ask_noul(&config_for(&server))
        .args(["--state", ""])
        .write_stdin("")
        .assert()
        .success()
        .stdout(NOUL_OUTPUT);
}

#[tokio::test]
async fn noul_rejects_stdin_that_is_not_utf8() {
    let server = MockServer::start().await;
    expect_no_requests(&server).await;

    ask_noul(&config_for(&server))
        .write_stdin(vec![0xff, 0xfe])
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: stdin is not valid UTF-8\n");
}

fn noul_with_stdin(config: &NamedTempFile, args: &[&str], stdin: impl Into<Stdio>) -> StdCommand {
    let mut command = StdCommand::new(assert_cmd::cargo::cargo_bin("gutcheck"));
    command
        .args(["ask", "noul", "Is it urgent?", "--config"])
        .arg(config.path())
        .args(args)
        .env("TYPESAFE_API_KEY", "test-key")
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Runs `gutcheck ask noul` with a stdin pipe that stays open and silent, as a
/// parent process might leave it.
fn noul_with_silent_stdin(config: &NamedTempFile, args: &[&str]) -> std::process::Output {
    let mut child = noul_with_stdin(config, args, Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take();
    let output = child.wait_with_output().unwrap();
    drop(stdin);
    output
}

#[tokio::test]
async fn state_flag_works_when_stdin_stays_open_and_silent() {
    let server = MockServer::start().await;
    mock_noul(&server, json!({"state": "text"})).await;

    let output = noul_with_silent_stdin(&config_for(&server), &["--state", "text"]);

    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), NOUL_OUTPUT);
}

#[tokio::test]
async fn state_flag_works_when_stdin_has_nothing_to_read() {
    let server = MockServer::start().await;
    mock_systemone(&server, 200, NOUL_SUCCESS).await;
    let config = config_for(&server);

    let (closed_pipe, writer) = std::io::pipe().unwrap();
    drop(writer);
    let empty_file = NamedTempFile::new().unwrap();
    let mut file_at_its_end = NamedTempFile::new().unwrap();
    file_at_its_end.write_all(b"used up").unwrap();
    let mut used_up = File::open(file_at_its_end.path()).unwrap();
    used_up.read_to_end(&mut Vec::new()).unwrap();

    let stdins: [Stdio; 4] = [
        Stdio::null(),
        closed_pipe.into(),
        File::open(empty_file.path()).unwrap().into(),
        used_up.into(),
    ];
    for stdin in stdins {
        let output = noul_with_stdin(&config, &["--state", "text"], stdin)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
        assert_eq!(String::from_utf8(output.stdout).unwrap(), NOUL_OUTPUT);
    }
}

/// The caller may still want what's on stdin, as in a `while read` loop, so a
/// command mustn't use any of it up.
#[tokio::test]
async fn state_flag_leaves_a_file_on_stdin_unread() {
    let server = MockServer::start().await;
    mock_noul(&server, json!({"state": "text"})).await;
    let mut input = NamedTempFile::new().unwrap();
    input.write_all(b"line one\n").unwrap();
    let mut reader = File::open(input.path()).unwrap();

    let output = noul_with_stdin(
        &config_for(&server),
        &["--state", "text"],
        reader.try_clone().unwrap(),
    )
    .output()
    .unwrap();

    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), NOUL_OUTPUT);
    assert!(output.stderr.is_empty());
    let mut left = String::new();
    reader.read_to_string(&mut left).unwrap();
    assert_eq!(left, "line one\n");
}

#[tokio::test]
async fn state_flag_leaves_late_stdin_data_for_the_caller() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/systemone"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(NOUL_SUCCESS)
                .set_delay(Duration::from_millis(300)),
        )
        .mount(&server)
        .await;
    let config = config_for(&server);
    let (mut reader, mut writer) = std::io::pipe().unwrap();

    let child = noul_with_stdin(&config, &["--state", "text"], reader.try_clone().unwrap())
        .spawn()
        .unwrap();
    // A request means input selection is over; later stdin data must remain unread.
    tokio::time::timeout(Duration::from_secs(20), async {
        while server.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the request should arrive");
    writer.write_all(b"x").unwrap();
    drop(writer);
    let output = child.wait_with_output().unwrap();

    assert_eq!(String::from_utf8(output.stdout).unwrap(), NOUL_OUTPUT);
    let mut left = Vec::new();
    reader.read_to_end(&mut left).unwrap();
    assert_eq!(left, b"x");
}

#[tokio::test]
async fn noul_stops_reading_stdin_past_the_size_limit() {
    let server = MockServer::start().await;
    expect_no_requests(&server).await;
    let mut endless = StdCommand::new("cat")
        .arg("/dev/zero")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    let output = noul_with_stdin(&config_for(&server), &[], endless.stdout.take().unwrap())
        .output()
        .unwrap();
    endless.kill().unwrap();
    endless.wait().unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "error: request body is over the API's 32 MiB limit\n"
    );
}

#[tokio::test]
async fn timeout_too_long_for_the_clock_still_works() {
    let server = MockServer::start().await;
    mock_noul(&server, json!({"state": "text"})).await;

    ask_noul(&config_for(&server))
        .args(["--state", "text", "--timeout", "18446744073709551615s"])
        .write_stdin("")
        .assert()
        .success()
        .stdout(NOUL_OUTPUT);
}

#[tokio::test]
async fn timeout_covers_waiting_on_stdin() {
    let server = MockServer::start().await;
    expect_no_requests(&server).await;

    let output = noul_with_silent_stdin(&config_for(&server), &["--timeout", "100ms"]);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "error: timed out after 100ms\n"
    );
}

#[tokio::test]
async fn noul_reports_the_message_of_an_object_detail() {
    let server = MockServer::start().await;
    let body = include_str!("fixtures/bad_request_object_400.json");
    mock_systemone(&server, 400, body).await;

    ask_noul(&config_for(&server))
        .args(["--state", "text", "--model", "does-not-exist"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: Unknown model: does-not-exist\n");
}

#[tokio::test]
async fn noul_reports_the_message_of_a_json_string_detail() {
    let server = MockServer::start().await;
    let body = include_str!("fixtures/bad_request_json_string_400.json");
    mock_systemone(&server, 400, body).await;

    ask_noul(&config_for(&server))
        .args(["--state", "text", "--model", "does-not-exist"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: Unknown model: does-not-exist\n");
}

#[tokio::test]
async fn noul_reports_api_errors_with_verbose_details() {
    let server = MockServer::start().await;
    let body = include_str!("fixtures/validation_error_422.json");
    mock_systemone(&server, 422, body).await;

    ask_noul(&config_for(&server))
        .args(["--state", "text", "--verbose"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(format!(
            "error: questions.noul.criteria: Field required\nHTTP status: 422\nresponse body: {body}\n"
        ));
}

#[tokio::test]
async fn noul_points_a_rejected_key_to_auth_validate() {
    let server = MockServer::start().await;
    mock_systemone(&server, 401, "").await;

    ask_noul(&config_for(&server))
        .args(["--state", "text"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: invalid or missing API key; check it with `gutcheck auth validate`\n");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn noul_needs_the_api_key_before_reading_state() {
    let config = config_with("");

    ask_noul(&config)
        .env_remove("TYPESAFE_API_KEY")
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: no API key: set TYPESAFE_API_KEY\n");
}

// The mock answers with a probability of 0.91.
#[rstest]
#[case::probability(&[], "0.91\n")]
#[case::default_boolean(&["--boolean"], "true\n")]
#[case::below_the_answer(&["--boolean", "--threshold", "0.9"], "true\n")]
#[case::equal_to_the_answer(&["--boolean", "--threshold", "0.91"], "false\n")]
#[case::above_the_answer(&["--boolean", "--threshold", "0.95"], "false\n")]
#[case::zero_cutoff(&["--boolean", "--threshold", "0"], "true\n")]
#[case::one_cutoff(&["--boolean", "--threshold", "1"], "false\n")]
#[case::json(&["--json"], "{\"type\":\"noul\",\"noul\":0.91}\n")]
#[tokio::test]
async fn noul_output_follows_the_flags(#[case] flags: &[&str], #[case] expected: &str) {
    let server = MockServer::start().await;
    mock_systemone(&server, 200, NOUL_SUCCESS).await;

    ask_noul(&config_for(&server))
        .args(["--state", "text"])
        .args(flags)
        .assert()
        .success()
        .stdout(expected.to_owned())
        .stderr("");
}

#[tokio::test]
async fn noul_false_answer_still_succeeds() {
    let server = MockServer::start().await;
    mock_systemone(
        &server,
        200,
        r#"{"answers":{"noul":{"type":"noul","noul":0}}}"#,
    )
    .await;

    ask_noul(&config_for(&server))
        .args(["--state", "text", "--boolean"])
        .assert()
        .code(0)
        .stdout("false\n");
}

/// Flag errors are caught while parsing, before the API key is even needed.
#[rstest]
#[case::threshold_above_range(&["--boolean", "--threshold=1.5"], "must be a number from 0 to 1")]
#[case::threshold_below_range(&["--boolean", "--threshold=-0.1"], "must be a number from 0 to 1")]
#[case::threshold_not_a_number(&["--boolean", "--threshold=NaN"], "must be a number from 0 to 1")]
#[case::threshold_text(&["--boolean", "--threshold=high"], "must be a number from 0 to 1")]
#[case::boolean_with_json(&["--boolean", "--json"], "cannot be used with")]
#[case::threshold_without_boolean(&["--threshold", "0.7"], "--boolean")]
#[case::repeated_state(&["--state", "second"], "multiple times")]
#[case::repeated_boolean(&["--boolean", "--boolean"], "multiple times")]
#[case::repeated_threshold(&["--boolean", "--threshold", "0.5", "--threshold", "0.7"], "multiple times")]
#[case::repeated_global(&["--verbose", "--verbose"], "multiple times")]
fn flag_errors_exit_1(#[case] flags: &[&str], #[case] stderr_contains: &str) {
    ask_noul(&config_with(""))
        .env_remove("TYPESAFE_API_KEY")
        .args(["--state", "text"])
        .args(flags)
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains(stderr_contains));
}

#[rstest]
#[case::round_down("0.912345678", &[], "0.912\n")]
#[case::round_up("0.9126", &[], "0.913\n")]
#[case::integer("1.0", &[], "1\n")]
#[case::trim_zeros("0.0100", &[], "0.01\n")]
#[case::tiny("1e-8", &[], "0\n")]
#[case::near_cutoff("0.5004", &[], "0.5\n")]
#[case::compare_before_rounding("0.5004", &["--boolean"], "true\n")]
#[case::json_preserves_precision("0.5004", &["--json"], "{\"type\":\"noul\",\"noul\":0.5004}\n")]
#[case::exact_middle("0.5", &["--boolean"], "false\n")]
#[tokio::test]
async fn noul_rounding_only_affects_plain_numeric_output(
    #[case] number: &str,
    #[case] flags: &[&str],
    #[case] expected: &str,
) {
    let server = MockServer::start().await;
    let body = format!(r#"{{"answers":{{"noul":{{"type":"noul","noul":{number}}}}}}}"#);
    mock_systemone(&server, 200, &body).await;

    ask_noul(&config_for(&server))
        .args(["--state", "text"])
        .args(flags)
        .assert()
        .success()
        .stdout(expected.to_owned());
}

const CHOICE_SUCCESS: &str = include_str!("fixtures/choice_success.json");

fn ask_choice(config: &NamedTempFile) -> Command {
    let mut command = gutcheck();
    command
        .args(["ask", "choice", "Which team?", "--config"])
        .arg(config.path())
        .env("TYPESAFE_API_KEY", "test-key");
    command
}

/// Bare keys are sent as `null`, descriptions as strings, in flag order.
#[rstest]
#[case::bare_keys(
    &["-o", "billing", "-o", "platform", "-o", "other"],
    r#"{"billing":null,"platform":null,"other":null}"#
)]
#[case::described_keys(
    &["-o", "billing=Payments, invoices", "--option", "platform=Infra, outages"],
    r#"{"billing":"Payments, invoices","platform":"Infra, outages"}"#
)]
#[case::mixed(
    &["-o", "platform=Infra", "-o", "billing", "-o", "other=Anything else"],
    r#"{"platform":"Infra","billing":null,"other":"Anything else"}"#
)]
#[case::split_at_the_first_equals(&["-o", "billing=Payments=refunds"], r#"{"billing":"Payments=refunds"}"#)]
#[case::empty_description(&["-o", "billing="], r#"{"billing":""}"#)]
#[tokio::test]
async fn choice_sends_the_options_and_prints_the_key(
    #[case] options: &[&str],
    #[case] criteria: &str,
) {
    let server = MockServer::start().await;
    let body = format!(
        r#"{{"model":"jev-latest","state":"the input","questions":{{"choice":{{"type":"choice","instructions":"Which team?","criteria":{criteria}}}}}}}"#
    );
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .and(body_string(body))
        .respond_with(ResponseTemplate::new(200).set_body_string(CHOICE_SUCCESS))
        .expect(1)
        .mount(&server)
        .await;

    ask_choice(&config_for(&server))
        .args(["--state", "the input"])
        .args(options)
        .assert()
        .success()
        .stdout("platform\n")
        .stderr("");
}

#[tokio::test]
async fn choice_reads_state_from_stdin() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .and(body_partial_json(json!({"state": "piped input\n"})))
        .respond_with(ResponseTemplate::new(200).set_body_string(CHOICE_SUCCESS))
        .expect(1)
        .mount(&server)
        .await;

    ask_choice(&config_for(&server))
        .args(["-o", "billing", "-o", "platform"])
        .write_stdin("piped input\n")
        .assert()
        .success()
        .stdout("platform\n");
}

#[tokio::test]
async fn choice_json_prints_only_the_answer_on_one_line() {
    let server = MockServer::start().await;
    mock_systemone(&server, 200, CHOICE_SUCCESS).await;

    ask_choice(&config_for(&server))
        .args(["--state", "text", "-o", "billing", "-o", "platform", "-o", "other", "--json"])
        .assert()
        .success()
        .stdout(
            "{\"type\":\"choice\",\"choice\":\"platform\",\"probabilities\":{\"billing\":0.04,\"platform\":0.93,\"other\":0.03},\"confidence\":0.91}\n",
        )
        .stderr("");
}

#[tokio::test]
async fn choice_rejects_an_answer_of_another_type() {
    let server = MockServer::start().await;
    mock_systemone(
        &server,
        200,
        r#"{"answers":{"choice":{"type":"noul","noul":0.5}}}"#,
    )
    .await;

    ask_choice(&config_for(&server))
        .args(["--state", "text", "-o", "billing"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: unexpected API response: it has no usable answer\n");
}

#[rstest]
#[case::no_options(&[], "--option")]
#[case::empty_key(&["-o", ""], "option key must not be empty")]
#[case::empty_key_with_description(&["-o", "=Payments"], "option key must not be empty")]
#[case::duplicate_bare(&["-o", "billing", "-o", "billing"], "duplicate option key \"billing\"")]
#[case::duplicate_described(&["-o", "billing=A", "-o", "billing=B"], "duplicate option key \"billing\"")]
#[case::duplicate_across_forms(&["-o", "billing", "-o", "billing=Payments"], "duplicate option key \"billing\"")]
#[case::repeated_state(&["-o", "a", "--state", "second"], "multiple times")]
#[case::repeated_json(&["-o", "a", "--json", "--json"], "multiple times")]
#[case::noul_flag(&["-o", "a", "--boolean"], "--boolean")]
#[tokio::test]
async fn choice_option_errors_exit_1_without_a_request(
    #[case] flags: &[&str],
    #[case] stderr_contains: &str,
) {
    let server = MockServer::start().await;
    expect_no_requests(&server).await;

    ask_choice(&config_for(&server))
        .args(["--state", "text"])
        .args(flags)
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains(stderr_contains));
}

#[tokio::test]
async fn choice_accepts_255_options_and_rejects_256() {
    let server = MockServer::start().await;
    mock_systemone(&server, 200, CHOICE_SUCCESS).await;
    let options = |count: usize| -> Vec<String> {
        (0..count)
            .flat_map(|i| ["-o".to_owned(), format!("k{i}")])
            .collect()
    };

    ask_choice(&config_for(&server))
        .args(["--state", "text"])
        .args(options(255))
        .assert()
        .success();
    ask_choice(&config_for(&server))
        .args(["--state", "text"])
        .args(options(256))
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains("255"));
}

const SCORE_SUCCESS: &str = include_str!("fixtures/score_success.json");

fn ask_score(config: &NamedTempFile) -> Command {
    let mut command = gutcheck();
    command
        .args([
            "ask",
            "score",
            "How frustrated is the customer?",
            "--config",
        ])
        .arg(config.path())
        .env("TYPESAFE_API_KEY", "test-key");
    command
}

fn score_answer(score: &str) -> String {
    format!(r#"{{"answers":{{"score":{{"type":"score","score":{score},"confidence":0.7}}}}}}"#)
}

/// Levels are sent as an array in flag order, so the first is `0`. Numbers
/// inside a description don't move it.
#[rstest]
#[case::calm_first(
    &["-l", "Calm", "-l", "Annoyed", "--level", "Angry"],
    r#"["Calm","Annoyed","Angry"]"#
)]
#[case::numbers_in_descriptions(
    &["-l", "2: Angry", "-l", "0: Calm"],
    r#"["2: Angry","0: Calm"]"#
)]
#[case::one_level(&["-l", "Calm"], r#"["Calm"]"#)]
#[tokio::test]
async fn score_sends_the_levels_in_flag_order(#[case] levels: &[&str], #[case] criteria: &str) {
    let server = MockServer::start().await;
    let body = format!(
        r#"{{"model":"jev-latest","state":"the input","questions":{{"score":{{"type":"score","instructions":"How frustrated is the customer?","criteria":{criteria}}}}}}}"#
    );
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .and(body_string(body))
        .respond_with(ResponseTemplate::new(200).set_body_string(SCORE_SUCCESS))
        .expect(1)
        .mount(&server)
        .await;

    ask_score(&config_for(&server))
        .args(["--state", "the input"])
        .args(levels)
        .assert()
        .success()
        .stdout("1.8\n")
        .stderr("");
}

#[tokio::test]
async fn score_reads_state_from_stdin() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .and(body_partial_json(json!({"state": "piped input\n"})))
        .respond_with(ResponseTemplate::new(200).set_body_string(SCORE_SUCCESS))
        .expect(1)
        .mount(&server)
        .await;

    ask_score(&config_for(&server))
        .args(["-l", "Calm", "-l", "Annoyed", "-l", "Angry"])
        .write_stdin("piped input\n")
        .assert()
        .success()
        .stdout("1.8\n");
}

/// The score is printed as the API sent it, with the shared plain-number
/// display and no snapping to a level or rescaling.
#[rstest]
#[case::fractional("1.8", "1.8\n")]
#[case::between_levels("0.5", "0.5\n")]
#[case::rounded("1.23456", "1.235\n")]
#[case::trailing_zeros("2.000", "2\n")]
#[case::whole("1", "1\n")]
#[case::tiny("1e-7", "0\n")]
#[case::negative_zero("-0.0001", "0\n")]
#[tokio::test]
async fn score_prints_a_plain_number(#[case] score: &str, #[case] expected: &str) {
    let server = MockServer::start().await;
    mock_systemone(&server, 200, &score_answer(score)).await;

    ask_score(&config_for(&server))
        .args([
            "--state", "text", "-l", "Calm", "-l", "Annoyed", "-l", "Angry",
        ])
        .assert()
        .success()
        .stdout(expected.to_owned())
        .stderr("");
}

#[tokio::test]
async fn score_json_prints_only_the_answer_on_one_line() {
    let server = MockServer::start().await;
    mock_systemone(&server, 200, SCORE_SUCCESS).await;

    ask_score(&config_for(&server))
        .args(["--state", "text", "-l", "Calm", "-l", "Annoyed", "-l", "Angry", "--json"])
        .assert()
        .success()
        .stdout(
            "{\"type\":\"score\",\"score\":1.8,\"legend\":{\"0\":\"Calm\",\"1\":\"Annoyed\",\"2\":\"Angry\"},\"probabilities\":{\"0\":0.02,\"1\":0.16,\"2\":0.82},\"confidence\":0.74}\n",
        )
        .stderr("");
}

#[tokio::test]
async fn score_json_keeps_the_unrounded_score() {
    let server = MockServer::start().await;
    mock_systemone(&server, 200, &score_answer("1.23456")).await;

    ask_score(&config_for(&server))
        .args([
            "--state", "text", "-l", "Calm", "-l", "Annoyed", "-l", "Angry", "--json",
        ])
        .assert()
        .success()
        .stdout("{\"type\":\"score\",\"score\":1.23456,\"confidence\":0.7}\n");
}

#[tokio::test]
async fn score_rejects_an_answer_of_another_type() {
    let server = MockServer::start().await;
    mock_systemone(
        &server,
        200,
        r#"{"answers":{"score":{"type":"noul","noul":0.5}}}"#,
    )
    .await;

    ask_score(&config_for(&server))
        .args(["--state", "text", "-l", "Calm"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("error: unexpected API response: it has no usable answer\n");
}

#[rstest]
#[case::no_levels(&[], "--level")]
#[case::repeated_json(&["-l", "a", "--json", "--json"], "multiple times")]
#[case::noul_flag(&["-l", "a", "--boolean"], "--boolean")]
#[tokio::test]
async fn score_level_errors_exit_1_without_a_request(
    #[case] flags: &[&str],
    #[case] stderr_contains: &str,
) {
    let server = MockServer::start().await;
    expect_no_requests(&server).await;

    ask_score(&config_for(&server))
        .args(["--state", "text"])
        .args(flags)
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains(stderr_contains));
}

#[tokio::test]
async fn score_accepts_10_levels_and_rejects_11() {
    let server = MockServer::start().await;
    mock_systemone(&server, 200, SCORE_SUCCESS).await;
    let levels = |count: usize| -> Vec<String> {
        (0..count)
            .flat_map(|i| ["-l".to_owned(), format!("level {i}")])
            .collect()
    };

    ask_score(&config_for(&server))
        .args(["--state", "text"])
        .args(levels(10))
        .assert()
        .success();
    ask_score(&config_for(&server))
        .args(["--state", "text"])
        .args(levels(11))
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains("10"));
}

/// Parser errors are one line on stderr, like every other error.
#[rstest]
#[case::empty_key(
    &["ask", "choice", "Q", "-o", "=Payments"],
    "error: invalid value '=Payments' for '--option': option key must not be empty\n"
)]
#[case::missing_option(
    &["ask", "choice", "Q"],
    "error: the following required arguments were not provided: --option\n"
)]
#[case::repeated_flag(
    &["ask", "noul", "Q", "--state", "a", "--state", "b"],
    "error: the argument '--state' cannot be used multiple times\n"
)]
#[case::unknown_flag(&["--bogus"], "error: unexpected argument '--bogus' found\n")]
#[case::similar_flag(
    &["ask", "noul", "Q", "--stat", "x"],
    "error: unexpected argument '--stat' found tip: a similar argument exists: '--state'\n"
)]
#[case::blank_line_in_a_value(
    &["ask", "choice", "Q", "-o", "=Payments\n\nrefunds"],
    "error: invalid value '=Payments refunds' for '--option': option key must not be empty\n"
)]
fn parser_errors_are_one_line(
    #[case] args: &[&str],
    #[case] stderr: &str,
    #[values(false, true)] force_colour: bool,
) {
    assert_parser_error(args, stderr, force_colour);
}

/// A word that isn't UTF-8 is reported with the bytes replaced, still on one
/// line, and the line break after them becomes a space.
#[cfg(unix)]
#[rstest]
fn non_utf8_parser_errors_are_one_line(#[values(false, true)] force_colour: bool) {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    assert_parser_error(
        &[
            OsStr::new("ask"),
            OsStr::new("noul"),
            OsStr::from_bytes(b"\xff\n"),
        ],
        "error: invalid value '\u{FFFD} ' for '<QUESTION>': \
         invalid utf-8 sequence of 1 bytes from index 0\n",
        force_colour,
    );
}

fn assert_parser_error(args: &[impl AsRef<std::ffi::OsStr>], stderr: &str, force_colour: bool) {
    let mut command = gutcheck();
    command
        .args(args)
        .env_remove("TYPESAFE_API_KEY")
        .env_remove("NO_COLOR");
    if force_colour {
        command.env("CLICOLOR_FORCE", "1");
    } else {
        command.env_remove("CLICOLOR_FORCE");
    }
    command
        .assert()
        .code(1)
        .stdout("")
        .stderr(stderr.to_owned());
}

#[test]
fn choice_help_goes_to_stdout() {
    gutcheck()
        .args(["ask", "choice", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--option"));
}

#[tokio::test]
async fn state_flag_works_in_a_while_read_loop() {
    let server = MockServer::start().await;
    mock_noul(&server, json!({"state": "first"})).await;
    mock_noul(&server, json!({"state": "second"})).await;
    let config = config_for(&server);
    let mut input = NamedTempFile::new().unwrap();
    input.write_all(b"first\nsecond\n").unwrap();

    let output = StdCommand::new("bash")
        .args([
            "-c",
            r#"while IFS= read -r line; do
                "$1" ask noul 'Is it urgent?' --state "$line" --config "$2" || exit 1
            done"#,
            "gutcheck-loop",
        ])
        .arg(assert_cmd::cargo::cargo_bin("gutcheck"))
        .arg(config.path())
        .env("TYPESAFE_API_KEY", "test-key")
        .stdin(File::open(input.path()).unwrap())
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"0.91\n0.91\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn usage_spec_matches_the_executable() {
    // The committed spec leaves out the version, so that a release's version bump
    // doesn't change it.
    let output = gutcheck()
        .arg("__usage_spec__")
        .env_remove("TYPESAFE_API_KEY")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let spec = String::from_utf8(output.stdout).unwrap();
    let version = format!("version \"{}\"\n", env!("CARGO_PKG_VERSION"));
    assert!(spec.contains(&version), "{spec}");
    assert_eq!(
        spec.replacen(&version, "", 1),
        include_str!("../gutcheck.usage.kdl")
    );
}

#[test]
fn claude_plugin_manifests_match_the_skill() {
    let read = |path: &str| -> serde_json::Value {
        let text = std::fs::read_to_string(format!("{}/{path}", env!("CARGO_MANIFEST_DIR")))
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    let plugin = read(".claude-plugin/plugin.json");
    assert_eq!(plugin["name"], "gutcheck");
    assert!(
        plugin["description"]
            .as_str()
            .is_some_and(|d| !d.is_empty())
    );
    let skill_name = include_str!("../skills/gutcheck/SKILL.md")
        .lines()
        .find_map(|line| line.strip_prefix("name: "))
        .expect("the skill has a name");
    assert_eq!(plugin["name"], skill_name);
    let marketplace = read(".claude-plugin/marketplace.json");
    let listed = &marketplace["plugins"][0];
    assert_eq!(listed["name"], plugin["name"]);
    assert_eq!(listed["source"], "./");
}

fn auth_status(config: &NamedTempFile) -> Command {
    let mut command = gutcheck();
    command
        .args(["auth", "status", "--config"])
        .arg(config.path())
        .env("TYPESAFE_API_KEY", "test-key");
    command
}

#[tokio::test]
async fn auth_status_reports_a_valid_key_from_the_environment() {
    let server = MockServer::start().await;
    mock_models(&server, 200, "{}").await;

    auth_status(&config_for(&server))
        .assert()
        .success()
        .stdout("source: env, valid: yes\n")
        .stderr("");
}

#[tokio::test]
async fn auth_status_reports_a_rejected_key_without_an_error_line() {
    let server = MockServer::start().await;
    mock_models(&server, 401, "").await;

    auth_status(&config_for(&server))
        .assert()
        .code(1)
        .stdout("source: env, valid: no (401)\n")
        .stderr("");
}

#[tokio::test]
async fn auth_status_says_unknown_when_the_check_fails() {
    let server = MockServer::start().await;
    mock_models(&server, 503, "").await;

    auth_status(&config_for(&server))
        .assert()
        .code(1)
        .stdout("source: env, valid: unknown\n")
        .stderr(predicate::str::starts_with("error: "))
        .stderr(predicate::str::contains("test-key").not());
}

#[cfg(not(target_os = "macos"))]
#[tokio::test]
async fn auth_status_with_no_key_sends_no_request() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;

    auth_status(&config_for(&server))
        .env_remove("TYPESAFE_API_KEY")
        .assert()
        .code(1)
        .stdout("source: none\n")
        .stderr("");
}
