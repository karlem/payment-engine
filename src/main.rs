mod engine;
mod parser;
mod types;

use std::env;
use std::error::Error;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use engine::Engine;
use parser::Transactions;
use types::format_units;

fn main() -> ExitCode {
    match run_cli() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run_cli() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let Some(path) = args.next().filter(|_| args.next().is_none()) else {
        return Err("Usage: payment-engine INPUT.csv".into());
    };

    let path = Path::new(&path);
    let input =
        File::open(path).map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    run(input, io::stdout().lock())
}

fn run(input: impl Read, output: impl Write) -> Result<(), Box<dyn Error>> {
    let mut transactions = Transactions::new(input)?;
    let mut engine = Engine::default();

    while let Some((client, transaction)) = transactions.read()? {
        // A declined operation still registers the client and processing continues.
        let _ = engine.apply(client, transaction);
    }

    let mut report = csv::Writer::from_writer(output);
    report.write_record(["client", "available", "held", "total", "locked"])?;
    for account in engine.summaries() {
        report.serialize((
            account.client,
            format_units(account.available),
            format_units(account.held),
            format_units(account.total),
            account.locked,
        ))?;
    }
    report.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::run;

    const HEADER: &str = "type,client,tx,amount\n";

    fn closing_rows(rows: &str) -> Vec<String> {
        let input = format!("{HEADER}{rows}");
        let mut output = Vec::new();
        run(input.as_bytes(), &mut output).unwrap();
        let report = String::from_utf8(output).unwrap();
        let mut lines = report.lines();
        assert_eq!(lines.next(), Some("client,available,held,total,locked"));
        let mut accounts: Vec<_> = lines.map(str::to_owned).collect();
        accounts.sort_unstable();
        accounts
    }

    #[test]
    fn withdraws_exact_available_funds_in_file_order() {
        assert_eq!(
            closing_rows(
                "deposit,1,100,3.0001\ndeposit,2,80,2\nwithdrawal,1,5,0.0001\nwithdrawal,1,1,3\n"
            ),
            [
                "1,0.0000,0.0000,0.0000,false",
                "2,2.0000,0.0000,2.0000,false"
            ],
        );
    }

    #[test]
    fn disputes_spent_deposits_and_keeps_held_funds_unavailable() {
        assert_eq!(
            closing_rows(
                "deposit,1,1,100\nwithdrawal,1,2,80\ndispute,1,1\n\
                 deposit,2,3,10\ndispute,2,3,\nwithdrawal,2,4,1\n"
            ),
            [
                "1,-80.0000,100.0000,20.0000,false",
                "2,0.0000,10.0000,10.0000,false"
            ],
        );
    }

    #[test]
    fn resolves_a_dispute_on_a_spent_deposit() {
        assert_eq!(
            closing_rows("deposit,1,1,100\nwithdrawal,1,2,80\ndispute,1,1\nresolve,1,1,\n"),
            ["1,20.0000,0.0000,20.0000,false"],
        );
    }

    #[test]
    fn charging_back_a_spent_deposit_can_create_debt() {
        assert_eq!(
            closing_rows("deposit,1,1,100\nwithdrawal,1,2,80\ndispute,1,1\nchargeback,1,1\n"),
            ["1,-80.0000,0.0000,-80.0000,true"],
        );
    }

    #[test]
    fn declined_first_events_register_clients_and_processing_continues() {
        assert_eq!(
            closing_rows(
                "withdrawal,1,1,5\ndeposit,2,2,0\nwithdrawal,3,3,-922337203685477.5808\n\
                 dispute,4,50\ndeposit,1,4,2\ndeposit,4,50,5\n"
            ),
            [
                "1,2.0000,0.0000,2.0000,false",
                "2,0.0000,0.0000,0.0000,false",
                "3,0.0000,0.0000,0.0000,false",
                "4,5.0000,0.0000,5.0000,false",
            ],
        );
    }

    #[test]
    fn sparse_ids_and_wide_balances_preserve_exact_amounts() {
        assert_eq!(
            closing_rows(
                "deposit,65535,4294967295,922337203685477.5807\ndeposit,1,90,0.0001\n\
                 deposit,65535,7,922337203685477.5807\n"
            ),
            [
                "1,0.0001,0.0000,0.0001,false",
                "65535,1844674407370955.1614,0.0000,1844674407370955.1614,false",
            ],
        );
    }

    #[test]
    fn trims_csv_and_accepts_both_reference_row_shapes() {
        for suffix in ["", ", "] {
            let input = format!(
                " type , client , tx , amount \n\
                 deposit , 1 , 9 , 3.0001 \n\
                 deposit , 1 , 8 , 1.0002 \n\
                 dispute , 1 , 9 {suffix}\n\
                 resolve , 1 , 9 {suffix}\n\
                 dispute , 1 , 8 {suffix}\n\
                 chargeback , 1 , 8 {suffix}\n"
            );
            let mut output = Vec::new();
            run(input.as_bytes(), &mut output).unwrap();
            assert_eq!(
                output,
                b"client,available,held,total,locked\n1,3.0001,0.0000,3.0001,true\n",
            );
        }
    }

    #[test]
    fn decodes_quoted_csv_fields() {
        let input = "\u{feff}\" type \",client,tx,amount\r\n\
                     \" deposit \",\"7\",10,\"\r\n3.0001 \" \r\n";
        let mut output = Vec::new();
        run(input.as_bytes(), &mut output).unwrap();
        assert_eq!(
            output,
            b"client,available,held,total,locked\n7,3.0001,0.0000,3.0001,false\n",
        );
    }

    #[test]
    fn header_only_input_produces_a_header_only_report() {
        assert!(closing_rows("").is_empty());
    }

    #[test]
    fn malformed_fields_report_the_final_row_without_writing_any_csv() {
        let cases = [
            ("dispute,1,1,1", "unexpected amount"),
            ("resolve,1,1,0", "unexpected amount"),
            ("chargeback,1,1,-1", "unexpected amount"),
            ("deposit,1,2", "missing amount"),
            ("withdrawal,1,2,", "missing amount"),
            ("deposit,1,2,1.00000", "four decimal places"),
            ("deposit,1,2,922337203685477.5808", "out of range"),
            ("deposit,1,2,-922337203685477.5809", "out of range"),
            ("deposit,1,2,1e2", "must be a decimal"),
            ("deposit,65536,2,1", "too large"),
            ("deposit,1,4294967296,1", "too large"),
            ("deposit,1,no,1", "invalid digit"),
            ("unknown,1,2,1", "unknown variant"),
            ("deposit,1,2,1,", "unexpected field"),
            ("dispute,1,", "cannot parse integer from empty string"),
            (r#"deposit,1,2,"1"#, "unterminated quoted field"),
            (r#"deposit,1,2,"1"2"#, "unexpected text after closing quote"),
        ];
        for (row, reason) in cases {
            let input = format!("{HEADER}deposit,1,1,3\n{row}");
            let mut output = Vec::new();
            let error = run(input.as_bytes(), &mut output).unwrap_err().to_string();

            assert!(output.is_empty(), "{row}");
            assert!(error.starts_with("row 3:"), "{row}: {error}");
            assert!(error.contains(reason), "{row}: {error}");
        }
    }

    #[test]
    fn a_successful_withdrawal_is_not_a_dispute_target() {
        assert_eq!(
            closing_rows("deposit,1,1,100\nwithdrawal,1,2,20\ndispute,1,2\n"),
            ["1,80.0000,0.0000,80.0000,false"],
        );
    }

    #[test]
    fn input_read_errors_prevent_the_report() {
        use std::io::{self, Read};

        struct BrokenInput;

        impl Read for BrokenInput {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("input failed"))
            }
        }

        let input = b"type,client,tx,amount\ndeposit,1,1,3\n"
            .as_slice()
            .chain(BrokenInput);
        let mut output = Vec::new();
        let error = run(input, &mut output).unwrap_err();

        assert!(error.to_string().contains("input failed"));
        assert!(output.is_empty());
    }

    #[test]
    fn output_write_and_flush_errors_fail_the_run() {
        use std::io::{self, Write};

        struct BrokenOutput {
            fail_write: bool,
        }

        impl Write for BrokenOutput {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.fail_write {
                    return Err(io::Error::other("write failed"));
                }
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::other("flush failed"))
            }
        }

        for (fail_write, reason) in [(true, "write failed"), (false, "flush failed")] {
            let error = run(HEADER.as_bytes(), BrokenOutput { fail_write }).unwrap_err();
            assert!(error.to_string().contains(reason));
        }
    }
}
