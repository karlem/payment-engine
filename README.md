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

## Documentation

The [docs folder](docs/) contains the specification, design rationale, and an edited record of the review.

| Document | What you’ll find |
|---|---|
| [Engine specification](docs/Payments-Engine-Spec.md) | The CSV contract, accounting rules, and 12 acceptance cases with expected balances. |
| [Design notes](docs/Payments-Engine-Design.md) | The alternatives considered, why each account owns its deposits, and options for processing clients concurrently. |
| [AI interaction](docs/AI-Interaction.md) | The design interview and a paraphrased implementation review showing how feedback changed the code. |

## Try two clients

```sh
cargo run --quiet -- tests/fixtures/two_clients.csv
```

Client 1 deposits 10 and tries to withdraw 8 twice. The first withdrawal leaves 2, so the second is declined. Client 2’s deposit of 7 goes on hold when disputed. The two rows can appear in either order.

```csv
client,available,held,total,locked
1,2.0000,0.0000,2.0000,false
2,0.0000,7.0000,7.0000,false
```

## Input and accounting

- The input header is `type,client,tx,amount`. The Rust `csv` crate handles quoting and trims headers and fields. It accepts some irregular quoting, so an amount written as `"1"2` decodes to `12`. Clients are unsigned 16-bit integers and transaction IDs are unsigned 32-bit integers. Original deposit and withdrawal IDs are assumed globally unique. Rows apply in file order.
- Deposits and withdrawals require decimal amounts with up to four fractional digits. Each request must fit signed 64-bit units of 0.0001, up to 922337203685477.5807 on the positive side. Zero and negative amounts are business declines. Balances use signed 128-bit units, and the report prints four decimal places.
- A `dispute`, `resolve`, or `chargeback` refers to a successful deposit of the named client. Its amount field can be omitted or empty. A dispute holds the original amount even if it has been spent, so available can go negative. Resolving releases the hold and allows a later dispute. A chargeback removes the hold, can leave a negative total, and permanently blocks deposits and withdrawals. Eligible notices on other deposits still apply.
- Every client named on a valid row appears in the report. Business declines leave balances unchanged and processing continues. An invalid header or decoded transaction fails with a CSV record number and reason on stderr and produces no report. A write failure after reporting begins can leave partial output.

## Design overview

`run` owns one engine for the input file. It reads a typed transaction, applies it to the named account, and repeats in file order. It writes the report after the last row so a bad row at the end cannot produce a misleading closing balance. [CLI and report writer](src/main.rs)

```mermaid
flowchart TD
    Read["Read next CSV record"] -->|Valid transaction| Engine["Engine selects the client's account"]
    Engine --> Account["Account checks and applies the transaction"]
    Account -->|Applied or declined| Read
    Read -->|Input error| Error["Report the error on stderr"]
    Read -->|Clean end of file| Report["Write account summaries to stdout"]
```

- **Validate at the input.** CSV rows have an optional amount, but each transaction kind has a specific shape. The parser constructs a Rust enum so a dispute can carry only a deposit reference. Another input format could produce the same transactions and reuse the accounting rules. [Parser](src/parser.rs) · [Transaction and amount types](src/types.rs)
- **Keep history with its owner.** The engine looks up the client, then the account looks up the deposit. A notice naming the wrong client therefore cannot move the owner’s money. Hash maps accommodate sparse IDs, and retaining only successful deposits keeps memory proportional to clients and deposits. [Engine](src/engine.rs) · [Account](src/account.rs)
- **Keep money exact.** Integer units of 0.0001 make a hold and its release cancel exactly. A request fits in a signed 64-bit integer. Balances use 128 bits so adding two maximum deposits still yields the correct total. The report derives total from available plus held. [Amount representation](src/types.rs) · [Account summary](src/account.rs)

## Future extension · concurrent clients

The CLI processes rows sequentially because the file already gives every transaction its position. A parallel runner could use the client ID to dispatch work. Each transaction touches one account, so client 2’s dispute can proceed while client 1’s withdrawals run in order.

```mermaid
flowchart LR
    Input["Rows in file order"] --> Route["Route by client ID"]
    Route --> Q1["Client 1 queue"]
    Route --> Q2["Client 2 queue"]
    Q1 --> A1["Apply under client 1's mutex"]
    Q2 --> A2["Apply under client 2's mutex"]
    A1 --> Done["After EOF and all work completes"]
    A2 --> Done
    Done --> Report["Write closing report"]
```

### What would the mutex protect?

One mutex would guard one entire `Account` for the duration of `Account::apply`: its available and held balances, its `locked` flag, and its deposit history. For a chargeback, the worker would acquire the mutex, verify the deposit is disputed, mark it charged back, reduce held funds, set the freeze flag, and release the mutex. A withdrawal against that account would then see the completed freeze. The freeze flag remains set after the mutex is released.

If workers shared the client lookup map, they could briefly lock the map to find or create an account and clone its handle, then release the map before acquiring the account mutex. CSV reads, queue waits, and report writes would happen outside both locks.

### Options without an account mutex

Both alternatives give a worker exclusive ownership of an account so it can call the existing `Account::apply(&mut self, …)` directly.

| Option | Who owns the account during an update? | What still needs coordination? |
|---|---|---|
| Fixed worker pool | The dispatcher moves an account and a batch of its events, in file order, to one worker. The worker returns the account after the batch. | Channels hand off ownership. The dispatcher can send the next batch for that client once the account returns. |
| One task per active client | A task owns one account for a bounded turn and processes its queued events in order. | The scheduler admits one task per client. A semaphore caps the total number of active tasks across clients. |

Exclusive ownership removes the account mutex. Channels and semaphores can still block, so these designs make no system-wide lock-free progress guarantee. The design notes describe how to try the worker-pool approach on bounded CSV batches. [Design notes](docs/Payments-Engine-Design.md#2-first-parallel-experiment-for-a-finite-csv)

All three designs need an ordering rule. With one CSV, the dispatcher already knows which withdrawal came first. If multiple streams feed the same client, the source must supply that order. Transaction IDs can arrive out of numeric order.
