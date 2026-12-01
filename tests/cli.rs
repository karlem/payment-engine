use std::path::Path;
use std::process::Command;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_payment-engine"))
}

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn reports_one_deposit_from_a_file() {
    let output = cli().arg(fixture("deposit.csv")).output().unwrap();

    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        output.stdout,
        b"client,available,held,total,locked\n7,3.0001,0.0000,3.0001,false\n"
    );
}

#[test]
fn malformed_final_row_fails_without_a_report() {
    let output = cli().arg(fixture("malformed.csv")).output().unwrap();

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    assert!(diagnostic.contains("row 3"), "{diagnostic}");
    assert!(diagnostic.contains("unexpected amount"), "{diagnostic}");
}

#[test]
fn invalid_arguments_and_unreadable_files_fail_on_stderr() {
    let failures = [
        (cli().output().unwrap(), "Usage:"),
        (
            cli()
                .arg(fixture("deposit.csv"))
                .arg("extra")
                .output()
                .unwrap(),
            "Usage:",
        ),
        (
            cli().arg(fixture("missing.csv")).output().unwrap(),
            "cannot open",
        ),
    ];
    for (output, expected_reason) in failures {
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let diagnostic = String::from_utf8(output.stderr).unwrap();
        assert!(diagnostic.contains(expected_reason), "{diagnostic}");
    }
}

#[test]
fn original_fixture_resolves_a_second_dispute_after_freeze() {
    let output = cli().arg(fixture("transactions.csv")).output().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());

    let report = String::from_utf8(output.stdout).unwrap();
    let mut lines = report.lines();
    assert_eq!(lines.next(), Some("client,available,held,total,locked"));
    let mut accounts: Vec<_> = lines.collect();
    accounts.sort_unstable();
    assert_eq!(
        accounts,
        [
            "11,0.2500,0.0000,0.2500,false",
            "7,-40.0000,0.0000,-40.0000,true"
        ],
    );
}
