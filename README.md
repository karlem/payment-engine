# Payment Engine

Read transactions from one CSV file and write the closing account report to stdout.

```sh
cargo run -- tests/fixtures/transactions.csv > accounts.csv
cargo test
```

The example report is shown in client order for readability. Output row order can vary.

```csv
client,available,held,total,locked
7,-40.0000,0.0000,-40.0000,true
11,0.2500,0.0000,0.2500,false
```

Client 7 withdraws 80 before the 100 deposit is charged back. Resolving the other dispute releases 40, leaving the frozen account with a total of −40.

## Input and accounting

- The input header is `type,client,tx,amount`. Headers and fields are trimmed. Clients are unsigned 16-bit integers and transaction IDs are unsigned 32-bit integers. Original deposit and withdrawal IDs are assumed globally unique. Rows apply in file order.
- Deposits and withdrawals require decimal amounts with up to four fractional digits. Each request must fit signed 64-bit units of 0.0001, up to 922337203685477.5807 on the positive side. Zero and negative amounts are business declines. Balances use signed 128-bit units, and the report prints four decimal places.
- A `dispute`, `resolve`, or `chargeback` refers to a successful deposit of the named client. Its amount field can be omitted or empty. A dispute holds the original amount even if it has been spent, so available can go negative. Resolving releases the hold and allows a later dispute. A chargeback removes the hold, can leave a negative total, and permanently blocks deposits and withdrawals. Eligible notices on other deposits still apply.
- Every client named on a valid row appears in the report. Business declines leave balances unchanged and processing continues. Malformed input fails with a CSV record number and reason on stderr and produces no report. A write failure after reporting begins can leave partial output.

The synchronous CSV runner streams typed transactions into the engine and reads summaries after EOF. Each account owns its balances, lock, and deposit history. A future input adapter can reuse the engine and must preserve event order within each client.
