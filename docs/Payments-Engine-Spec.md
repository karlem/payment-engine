# Rust payments engine specification

**Private planning document · Direct implementation from the agreed specification**

This specification fixes the accounting rules, CLI contract, ownership of state, and observable acceptance criteria. The numbered acceptance cases guide test-first implementation.

## Problem Statement

An operator receives a chronological CSV feed for multiple clients and needs one accurate closing balance per client. A deposit can be contested after its proceeds have been withdrawn. Several deposits on the same account can be disputed at once. The operator needs a report that shows what is available, what is held, and which accounts are frozen, including when a reversal leaves the client owing money.

## Solution

Build a small, synchronous Rust CLI that streams the input once and writes a final CSV report. A typed accounting engine applies each event to the named client's single asset account. Each deposit has its own dispute history. The account updates that deposit's state and the associated balances together. The partner feed reports claims and their outcomes. The engine records them.

## User Stories

1. As an operator, I want to give the binary one CSV path and redirect stdout, so I can use standard shell tools to collect the report.
2. As an operator, I want events applied in file order across interleaved clients and unordered IDs, so the report reflects the chronology I supplied.
3. As an operator, I want exact amounts down to 0.0001, so small deposits, withdrawals, and reversals reconcile.
4. As an operator, I want every client named on a valid row to appear, so I can distinguish an empty account from a client absent from the feed.
5. As an account holder, I want a withdrawal limited to available funds, so money on hold cannot be spent.
6. As a partner, I want to dispute an original deposit by client and transaction ID, so the engine can hold the correct amount even after it was spent.
7. As a partner, I want several claims on one account to progress independently, so settling one deposit affects only its own hold.
8. As a partner, I want a resolution to release the hold and a chargeback to remove it, so each outcome has the correct accounting effect.
9. As an operator, I want a successful chargeback to freeze client activity while later partner notices still settle earlier deposits, so the final report includes both the restriction and the correct balances.
10. As an operator, I want unknown references, wrong owners, and invalid dispute transitions to leave balances intact, so one erroneous notice cannot move another client's money or apply a hold twice.
11. As an operator, I want malformed input reported with its location, so I can correct the feed before relying on a closing report.
12. As a maintainer, I want to exercise accounting rules through typed events and summaries, so I can change an input format or the internal layout independently.
13. As a reviewer, I want documented assumptions and worked examples, so I can verify the implementation where the original requirements allow more than one interpretation.

## Implementation Decisions

### CLI and CSV contract

- Ship a standard Cargo crate. The invocation is `cargo run -- transactions.csv > accounts.csv`. The binary takes exactly one positional input path. Report CSV goes to stdout and diagnostics go to stderr.
- Input header: `type,client,tx,amount`. Accept surrounding whitespace on headers and fields. Determine the event kind first, then validate its fields. Use the Rust `csv` crate and Serde for ordinary CSV decoding, typed fields, and serialization. Accept the crate’s quoting behavior and validate the decoded fields.
- `client` is a `u16` and `tx` is a `u32`. Original deposit and withdrawal IDs are globally unique by input contract. A follow-up uses the original ID as a reference. File order establishes chronology. Gaps and decreasing IDs are valid.
- Deposits and withdrawals require a decimal amount. A dispute, resolve, or chargeback accepts either an omitted final field or an empty one. A supplied amount on those events is malformed. Validate the resulting row shape even when accepting variable-width records.
- After clean input EOF, emit the header `client,available,held,total,locked` and one row per observed client. Output order is free. Print exact decimal values with up to four fractional digits or fixed four-place padding, and lowercase `true` or `false`. Header-only input yields the output header alone.
- Malformed input fails the run. Examples include an unknown event kind, an invalid or out-of-range ID, missing required data, an unexpected field, an unreadable amount, excess precision, or a quantity outside the supported numeric range. Identify the row and reason on stderr, exit unsuccessfully, and emit no account report. Surface file and output errors, including flush failures. Once output writing has begun, an output-device failure can leave a partial report.

### Accounts, amounts and ownership

- Create one initially unlocked, zero-balance account on the first structurally valid event naming a client. This includes a first declined withdrawal, a parsed nonpositive amount, or an unknown transaction reference. A business rejection continues the run. Beyond first-seen account creation, a rejected event changes no state.
- Use exact fixed-point amounts with 10,000 units per whole unit. A parsed request amount fits a signed `i64` in those units. Its maximum positive value is **922337203685477.5807**. The engine accepts monetary movements only for positive amounts. Zero and representable negatives are business declines. Unrepresentable or malformed decimals are input errors. Reject excess precision rather than rounding it away.
- Store available and held balances in signed `i128` units, and calculate total as their sum. This accommodates the sum of many individually valid deposits. Guard conversions and calculations against wrapping or partial updates.
- Keep a sparse hash map of clients. Each account owns a sparse hash map containing only its successful deposits, keyed by original transaction ID. Retain the original positive amount and dispute state. Withdrawals and follow-up rows need no history of their own. Global uniqueness of original IDs is assumed, so a second global index or duplicate-input policy is unnecessary for this contract.
- Update the selected account in place. Account and deposit lookups take expected constant time. Memory grows with observed clients and retained deposits. A large transaction ID does not allocate space for preceding IDs. Avoid copying an account's deposit history for each event. The report reads accumulated balances directly.

### Accounting transitions

In this table, **a** is the positive amount of the request for a deposit or withdrawal, and the original deposit amount for a partner notice. Balance changes are expressed in the account's units.

| Event | Applies when | Available | Held | Other effect |
|---|---|---:|---:|---|
| Deposit | Account is unlocked | +a | 0 | Record this deposit as posted |
| Withdrawal | Account is unlocked and available ≥ a | −a | 0 | A withdrawal may consume the exact available balance |
| Dispute | This client's original deposit is posted | −a | +a | Mark this deposit disputed |
| Resolve | This client's original deposit is disputed | +a | −a | Return this deposit to posted |
| Chargeback | This client's original deposit is disputed | 0 | −a | Mark this deposit charged back and lock the account |

**Dispute eligibility.** Only a successful deposit can enter dispute. A chargeback takes value out of the account, which undoes a deposit. Reversing a withdrawal would require putting value back. Unknown IDs, withdrawal IDs and IDs belonging to another client therefore have no effect on balances. Evaluate each reference when its row arrives. If the original deposit appears later, it starts as posted.

**Spent funds.** Apply the full hold even when the deposit has already been spent. Available can become negative on dispute, and total can become negative on chargeback. Declining such a dispute would let an earlier withdrawal defeat the reversal.

**Repeated notices.** An already disputed deposit cannot be held again. A resolve or chargeback requires an open dispute on that deposit. A charged-back deposit is terminal. A resolved deposit can be disputed again. The input has no distinct dispute-event ID, so a subsequent valid dispute is interpreted in file order as a new claim.

**Freeze and independent holds.** A successful chargeback permanently blocks new deposits and withdrawals. Partner notices can still open, resolve or charge back disputes on eligible earlier deposits, including a first notice received after the freeze. Finishing another dispute leaves the lock set. At every step, held equals the sum of deposits currently under dispute, and total equals available plus held.

### Module interfaces and ownership

| File | Responsibility |
|---|---|
| `main.rs` | CLI arguments, file and stdout, the reader/writer run loop, and process-level errors. Continue after typed business rejections. Propagate input and output failures. |
| `parser.rs` | CSV-specific Serde row types, validation, and row-numbered errors. Produce a client ID and typed transaction. |
| `types.rs` | Parsed types shared with the engine, including IDs, transaction variants and exact money representation. These types can be constructed by a future input adapter. |
| `engine.rs` | Route each transaction to its client's account. Expose read-only summaries and `apply(&mut self, client_id, transaction) -> Result<(), Rejection>`. |
| `account.rs` | Own the balances, deposits and dispute states. Apply the accounting rules and report business rejections such as insufficient funds or a missing open dispute. |

The CLI owns one engine and applies events in file order. Each account update synchronously changes only the selected account and its deposits. Events for the same client must remain ordered. Different clients may be processed independently by a future runner. Scheduling is a runner decision.

## Testing Decisions

Test behavior through the reader/writer runner and the engine's typed event and summary interface. Exercise the real binary at least once for its process contract. Use actual CSV bytes and in-memory account state. Compare multi-client output by client ID. There is no existing crate or test suite to preserve. Earlier source reviews informed the wrong-owner, spent-deposit and post-freeze cases below.

In the examples, balance tuples are **(available, held, total, locked)**. Each letter identifies a distinct original transaction within its case.

| ID | Scenario | Observable result |
|---|---|---|
| AC01 | Deposit 3.0001, withdraw 0.0001, then withdraw exactly 3. | Final tuple (0, 0, 0, false). Interleaved rows for another client leave its own balance independent. |
| AC02 | First event for a client is a withdrawal of 5. Another client's first event has a zero or negative amount. | Both clients appear with (0, 0, 0, false). A subsequent valid row is processed. |
| AC03 | Deposit A = 100, withdraw 80, dispute A. Run each possible settlement from that point. | On dispute (−80, 100, 20, false). Resolve gives (20, 0, 20, false). Chargeback instead gives (−80, 0, −80, true). |
| AC04 | Deposit A = 100 and B = 40. Dispute both. Charge back A twice, then resolve B. | After the first chargeback (0, 40, 40, true). The repeat changes nothing. Final tuple (40, 0, 40, true). |
| AC05 | With A = 100 and B = 40 posted, dispute and charge back A. Attempt a new deposit and withdrawal. Then dispute B for the first time and charge it back. | Client activity is declined. B's hold gives (0, 40, 40, true). Final tuple (0, 0, 0, true). |
| AC06 | Start with a posted deposit. Dispute it twice, resolve twice, open a fresh dispute and charge it back. Repeat notices on the terminal deposit. | Exactly one hold per open dispute. Resolution restores the original amount once. A later claim is accepted after resolve. Each terminal repeat has no effect. |
| AC07 | A different client attempts to resolve or charge back the owner's held deposit. Try an unknown ID and a successful withdrawal ID as dispute targets. | The owner's hold stays intact. The wrong client is never locked. No invalid reference moves funds, even when the named client has enough available. |
| AC08 | Deposit 10, put the full 10 on hold, then attempt to withdraw 1. | Withdrawal is declined even though total is 10. The tuple stays (0, 10, 10, false). |
| AC09 | Use sparse, out-of-order IDs including client 65535 and transaction 4294967295. Deposit the maximum supported amount twice to one account under different IDs. | ID magnitude and order do not affect routing. The combined available and total are 1844674407370955.1614. |
| AC10 | Supply surrounding whitespace, fractional amounts to four places, and every reference-only event with an omitted or empty amount field. | Both row shapes decode to the same operations. Reports preserve exact values. A header-only file emits the five-column output header. |
| AC11 | Follow valid activity with a malformed last row. Cover an amount on a dispute, a missing deposit amount, excess precision, invalid IDs and a bad event kind. | An input error identifies the offending row. The process exits unsuccessfully and stdout is empty. |
| AC12 | Run the compiled binary with a valid file path, then with missing or extra arguments or an unreadable file. | The valid invocation writes the CSV report to stdout. Invalid invocations fail and send a diagnostic to stderr. |

## Out of Scope

The CLI processes one input file sequentially. Parallel workers, TCP ingestion, timestamp sorting, replay protocols, durable storage, a global transaction lookup service, multiple assets, dispute adjudication, account unlocking, partial claims, and recovery of negative balances are outside this version.

## Further Notes

**Future concurrency.** Different clients can be processed independently. A server sharing client state across streams must preserve the order of events for each client. One ordered source per client is sufficient for live delivery. Multiple sources need an explicit ordering guarantee, for example a consecutive per-client event sequence and recovery of gaps. Global transaction IDs identify original operations and cannot supply that order. A production service would isolate malformed input to the affected stream and define replay behavior. The CLI needs only a short README note on this subject.

**Delivery.** Review against a clean Cargo build, the agreed CLI invocation, formatting, automated tests, and a short README explaining assumptions, error behavior, numerical bounds, and the design's extension points. Include original test fixtures used for verification. Use neutral naming in the submission and keep the supplied brief and derivative planning materials, including this private specification, outside the submission repository. Use the agreed spec directly for implementation.
