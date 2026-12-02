use std::io::Read;

use anyhow::{Context, Result, bail, ensure};
use csv::{ReaderBuilder, StringRecord, Trim};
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

/// Validates the header immediately. Each iterator step decodes the next transaction.
pub(crate) fn read_transactions(
    input: impl Read,
) -> Result<impl Iterator<Item = Result<(ClientId, Transaction)>>> {
    let mut reader = ReaderBuilder::new()
        .flexible(true)
        .trim(Trim::All)
        .from_reader(input);
    let header = reader.headers().context("row 1")?;
    if !header.iter().eq(["type", "client", "tx", "amount"]) {
        bail!("row 1: expected header type,client,tx,amount");
    }

    Ok(reader.into_records().enumerate().map(|(index, record)| {
        // The header occupies the first CSV record.
        let location = || format!("row {}", index + 2);
        let record = record.with_context(location)?;
        parse_record(&record).with_context(location)
    }))
}

fn parse_record(record: &StringRecord) -> Result<(ClientId, Transaction)> {
    let row: Row<'_> = record.deserialize(None)?;
    ensure!(record.len() <= 4, "unexpected field");
    let id = row.tx;
    let transaction = match (row.kind, row.amount) {
        (Kind::Deposit, Some(amount)) => Transaction::Deposit {
            id,
            amount: amount.parse()?,
        },
        (Kind::Withdrawal, Some(amount)) => Transaction::Withdrawal {
            amount: amount.parse()?,
        },
        (Kind::Deposit | Kind::Withdrawal, None) => bail!("missing amount"),
        (Kind::Dispute, None) => Transaction::Dispute { id },
        (Kind::Resolve, None) => Transaction::Resolve { id },
        (Kind::Chargeback, None) => Transaction::Chargeback { id },
        (Kind::Dispute | Kind::Resolve | Kind::Chargeback, Some(_)) => {
            bail!("unexpected amount for a reference-only event")
        }
    };
    Ok((row.client, transaction))
}
