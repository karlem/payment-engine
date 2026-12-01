use std::io::{self, Read};

use csv::{Reader, ReaderBuilder, StringRecord, Trim};
use serde::Deserialize;

use crate::types::{ClientId, Transaction, TransactionId};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Deposit,
    Withdrawal,
    Dispute,
    Resolve,
    Chargeback,
}

#[derive(Deserialize)]
struct Row<'a> {
    kind: Kind,
    client: ClientId,
    tx: TransactionId,
    #[serde(default)]
    amount: Option<&'a str>,
}

pub(crate) struct Transactions<R> {
    reader: Reader<CsvInput<R>>,
    record: StringRecord,
}

impl<R: Read> Transactions<R> {
    pub(crate) fn new(input: R) -> io::Result<Self> {
        let mut reader = ReaderBuilder::new()
            .flexible(true)
            .trim(Trim::All)
            .from_reader(CsvInput::new(input));
        let header = reader.headers().map_err(|error| csv_error(1, error))?;
        if !header.iter().eq(["type", "client", "tx", "amount"]) {
            return Err(row_error(1, "expected header type,client,tx,amount"));
        }
        Ok(Self {
            reader,
            record: StringRecord::new(),
        })
    }

    pub(crate) fn read(&mut self) -> io::Result<Option<(ClientId, Transaction)>> {
        let row_number = self.reader.position().record() + 1;
        if !self
            .reader
            .read_record(&mut self.record)
            .map_err(|error| csv_error(row_number, error))?
        {
            return Ok(None);
        }

        let row: Row<'_> = self
            .record
            .deserialize(None)
            .map_err(|error| csv_error(row_number, error))?;
        if self.record.len() > 4 {
            return Err(row_error(row_number, "unexpected field"));
        }

        let amount = || {
            row.amount
                .ok_or_else(|| row_error(row_number, "missing amount"))?
                .parse()
                .map_err(|reason| row_error(row_number, reason))
        };
        let reference = || {
            if row.amount.is_some() {
                return Err(row_error(
                    row_number,
                    "unexpected amount for a reference-only event",
                ));
            }
            Ok(row.tx)
        };
        let transaction = match row.kind {
            Kind::Deposit => Transaction::Deposit {
                id: row.tx,
                amount: amount()?,
            },
            Kind::Withdrawal => Transaction::Withdrawal { amount: amount()? },
            Kind::Dispute => Transaction::Dispute { id: reference()? },
            Kind::Resolve => Transaction::Resolve { id: reference()? },
            Kind::Chargeback => Transaction::Chargeback { id: reference()? },
        };
        Ok(Some((row.client, transaction)))
    }
}

fn csv_error(row_number: u64, error: csv::Error) -> io::Error {
    let row_number = error.position().map_or(row_number, |pos| pos.record() + 1);
    let kind = match error.kind() {
        csv::ErrorKind::Io(error) => error.kind(),
        _ => io::ErrorKind::InvalidData,
    };
    io::Error::new(kind, format!("row {row_number}: {error}"))
}

fn row_error(row_number: u64, reason: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("row {row_number}: {reason}"),
    )
}

// The CSV decoder can recover from broken quoting. Check quote boundaries
// before decoding so a damaged record cannot become a valid transaction.
struct CsvInput<R> {
    input: R,
    field: FieldSyntax,
    at_start: bool,
    invalid: Option<&'static str>,
}

impl<R> CsvInput<R> {
    fn new(input: R) -> Self {
        Self {
            input,
            field: FieldSyntax::Start,
            at_start: true,
            invalid: None,
        }
    }
}

impl<R: Read> Read for CsvInput<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(reason) = self.invalid {
            return Err(io::Error::new(io::ErrorKind::InvalidData, reason));
        }

        let len = self.input.read(buf)?;
        if len == 0 && matches!(self.field, FieldSyntax::Quoted) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unterminated quoted field",
            ));
        }

        let mut start = 0;
        if self.at_start && len != 0 {
            self.at_start = false;
            if buf[..len].starts_with(b"\xEF\xBB\xBF") {
                start = 3;
            }
        }
        for (index, &byte) in buf[..len].iter().enumerate().skip(start) {
            match self.field.advance(byte) {
                Ok(field) => self.field = field,
                Err(reason) => {
                    // Let the decoder consume earlier records before surfacing this error.
                    self.invalid = Some(reason);
                    if index == 0 {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, reason));
                    }
                    return Ok(index);
                }
            }
        }
        Ok(len)
    }
}

#[derive(Clone, Copy)]
enum FieldSyntax {
    Start,
    Unquoted,
    Quoted,
    ClosingQuote,
    AfterQuotePadding,
}

impl FieldSyntax {
    fn advance(self, byte: u8) -> Result<Self, &'static str> {
        use FieldSyntax::*;

        match (self, byte) {
            (Start | ClosingQuote, b'"') => Ok(Quoted),
            (Quoted, b'"') => Ok(ClosingQuote),
            (Quoted, _) => Ok(Quoted),
            (_, b',' | b'\r' | b'\n') => Ok(Start),
            (ClosingQuote | AfterQuotePadding, b' ' | b'\t') => Ok(AfterQuotePadding),
            (ClosingQuote | AfterQuotePadding, _) => Err("unexpected text after closing quote"),
            (Unquoted, b'"') => Err("quote in an unquoted field"),
            (Start | Unquoted, _) => Ok(Unquoted),
        }
    }
}
