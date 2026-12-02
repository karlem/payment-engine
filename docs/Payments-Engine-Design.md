# Rust payments engine

## The design decision

The CSV runner owns the ordered input and final report. The payments engine owns the accounts. An account owns both its balances and the original deposits that can change those balances later. A caller submits one typed transaction and can read account summaries. Only the account can change a deposit's state and the associated money together.

## Three possible interfaces

| Interface | What the caller gets | Tradeoff |
|---|---|---|
| `run(reader, writer)` alone | Execute the entire CSV job, including validation and output. | Expressing a dispute test requires a CSV fixture. A future source of typed transactions would have to enter through CSV. |
| `Account::apply(operation)` and `Account::summary()` | Operate on one account with minimal setup. | Each caller has to route clients, create new accounts consistently, and assemble the report. |
| `Engine::apply(client, transaction)` and `Engine::summaries()` | Apply the next event and observe the result, with routing and ownership enforced. | A small outer type owns the client map. The actual money movement stays private on `Account`. |

Choose the third interface inside the first. Expose the engine within the crate. The CLI gets one reader/writer entry point. Tests and a future transport can reuse the same typed engine. A mutable account accessor would let callers bypass its rules.

## Rust layout

| File | Responsibility |
|---|---|
| `main.rs` | Own the CLI and the reader/writer run loop. Apply rows in order. Continue on typed business rejections. Emit summaries only after clean EOF and propagate read, write and flush failures. |
| `parser.rs` | Own the private Serde input representation. Decode CSV into a client ID and typed transaction or a row-numbered input error. |
| `types.rs` | Share transaction variants, IDs and exact money types between parser and engine. Keep CSV attributes on the private input representation. |
| `engine.rs` | Select or create the named client's account, apply the transaction, and expose closing summaries. |
| `account.rs` | Own balances, the lock, and deposit history. Apply each accounting transition and return a typed rejection when its preconditions fail. |

~~~mermaid
flowchart TD
    R["main: stream input"] --> P["parser: decode row"]
    P -->|typed transaction| E["engine: select account"]
    P -->|malformed| F["report error and exit"]
    E --> A["account: apply one transition"]
    A -->|applied or declined| R
    R -->|clean EOF| S["read summaries and write CSV"]
~~~

The engine creates a zero-balance account on the first structurally valid row that identifies it, even if the operation is declined. Request amounts are signed. The account checks that a deposit or withdrawal is positive before moving funds, and records the amount of each successful deposit. Thus a first withdrawal of 0 or −5 registers the client and changes no balance. An unreadable amount is a fatal input error. This keeps the CSV runner free of banking decisions.

The reference-only variants carry a transaction ID. For disputes, resolutions and chargebacks the fourth CSV field can be empty or omitted. A supplied amount is malformed. The amount always comes from the original deposit.

## What the accounting interface hides

- The engine stores a sparse client map. Each account stores only its successful deposits in a sparse transaction map. A reference to another client's deposit is absent from the selected account by construction.
- Each deposit has one state: `Posted`, `Disputed` or `ChargedBack`. Resolving returns it to `Posted`. Charging it back is final. The original transaction ID identifies the deposit throughout.
- The account's `held` balance equals the sum of the amounts of its currently disputed deposits. Each event updates only the referenced deposit and its contribution to that sum. Accumulators avoid scanning deposit histories when reporting balances.
- A withdrawal requires sufficient available funds. A dispute moves the full deposit amount from available to held even after funds were spent. Resolving releases the hold. A chargeback removes the hold and locks the account. Total is derived as available plus held.
- The lock blocks deposits and withdrawals. It persists while valid dispute notices for earlier deposits continue to settle. Each operation checks the conditions it needs before changing any state.

Keep maps private and update accounts in place. Storing the account's deposit map by value is efficient when accessed through a mutable reference. Cloning the account to process an event would copy its history.

## Beyond v1 · proposed extension path

Two optional execution models preserve the same account interface:

- **Semaphore-limited tasks for active clients.** Keep pending events ordered by client. Admit at most one task for a given client and acquire a global permit before spawning it. Each admitted task exclusively owns its account for a bounded turn. The semaphore limits concurrency; the per-client admission rule prevents overlapping turns. Pending input needs a separate bound.
- **Channels and a fixed worker pool.** Workers can handle any client. A dispatcher hands off one account and its ordered batch, marks the client in flight, and makes it eligible again only after the account comes back. Sending individual events from a shared FIFO to arbitrary workers would allow two events for the same client to overlap.

Both options permit ordinary mutable access to the account without an account mutex. Channels, admission and ownership handoff still require synchronization. Neither option is required for v1.

### 1. Establish the baseline

Keep v1 synchronous. For the same ordered input capture outcomes, final balances, throughput, peak memory and time spent in parsing, accounting and report output. Use many independent clients, one hot client and a mixed distribution. If parsing or output dominates, parallel account updates may add coordination without improving total time. Choose the change against a measured workload and an agreed latency or throughput target.

### 2. First parallel experiment for a finite CSV

Read a bounded batch of rows in file order. Group events by client while preserving each client's row order. For each distinct client, the coordinator temporarily moves its existing account and its group of events to one job. A bounded worker pool runs groups concurrently. Each job calls the same synchronous account transition for every event in its group and returns the account. The coordinator restores all accounts before starting the next batch. Account ownership moves with its deposit map; its history need not be cloned. Final reporting still waits for clean EOF.

~~~mermaid
flowchart TD
    B["Bounded batch in file order"] --> G["Group by client"]
    G --> A["Worker: client 7, events in order"]
    G --> C["Worker: client 8, events in order"]
    A --> J["Return accounts to coordinator"]
    C --> J
    J -->|next batch| B
    J -->|EOF| S["Closing report"]
~~~

This design bounds in-flight work and requires no permanent worker or inbox per client. The coordinator is the sole owner of its map and a worker exclusively owns each account it updates. The batch barrier can make a short job wait for a hot client's group before the next batch starts. Vary batch size, worker count and client skew, then compare with the sequential baseline. The concurrent runner can live inside the accounting module to reuse private transitions while exposing a narrow runner interface. Keep the synchronous engine as a reference and fallback. Serial and parallel runs must yield identical per-client outcomes and summaries, including when a dispute crosses a batch boundary. Compare outcomes by input row if completion order differs.

### 3. Continuous streams, if required

A live service first needs an ordering contract. One ordered producer per client is the simplest case. If multiple producers represent an existing business chronology, agree on an authoritative per-client event sequence or ordered upstream log. Transaction IDs are sparse and reused for notices; sorting them cannot restore event order. If sequence 18 arrives before 17, pause that client, recover 17 and keep unrelated clients eligible. Bound gaps and queues; define how a publisher learns to pause or retry.

If the batch barrier misses the service's latency target, try a bounded ready queue of client IDs. A coordinator owns pending events and tracks idle, ready and in-flight clients. Dispatch only a ready client, move its account to one worker, process a bounded turn, then return ownership and requeue it if more events arrived. Inter-worker handoff must synchronize publication. Readers take an owner-produced summary; a financial update becomes visible only after its complete transition. This provides exclusive mutation per client. It makes no system-wide lock-free progress claim. A hot client remains serial; bounded turns let other clients use freed capacity. Bound total admission as well as each client's backlog and avoid waiting on one full client queue in a shared dispatcher. For a live cross-client report, define a coordinated cut or watermark; v1 gets that cut from EOF.

### 4. Durable acknowledgments, if required

For a server promising recovery, add a stable event identity or an authoritative client sequence. Bind it to the request payload. A deposit ID alone cannot distinguish dispute, resolve and a legitimate later dispute on the same deposit. Commit the account and deposit changes, the processed event identity or cursor, and its outcome together. Acknowledge after commit. A crash before commit permits replay; a crash after commit but before the acknowledgment returns the recorded outcome on retry. Record business rejections too if retries promise the same response. Define database durability and failover guarantees before promising survival of machine loss.

Start migration with replay in shadow mode and compare closing reports and per-event results. Keep one authoritative writer for each client during cutover. Drain in-flight work and transfer state at a known cursor. Failover with overlapping owners requires storage-enforced ownership fencing. Roll back by draining to a known cursor and handing ownership back. A cross-client transfer would introduce a new multi-account invariant and require its own design.

### Acceptance checks for future runners

- Two withdrawals of 80 against 100 must yield exactly one success and an ending balance of 20. Both reading 100 before either update would violate the account invariant.
- Compare generated short histories against the sequential engine, checking per-client results and summaries. Include duplicate notices, late resolutions after freeze, and rejected first events.
- Delay a hot client, send traffic for cold clients, and measure cold-client tail latency, backlog bounds and recovery. Report skew and the busiest client alongside aggregate throughput.
- For durable processing, inject failures immediately before commit and after commit before acknowledgment. Retry the same event, then retry its identity with a different payload and verify conflict detection.

Design review references: [Architecture tradeoffs](https://github.com/karlem/skills/blob/main/architecture/architecture-tradeoffs/SKILL.md), [concurrent programming](https://github.com/karlem/skills/blob/main/concurrency/concurrent-programming/SKILL.md), and [distributed systems](https://github.com/karlem/skills/blob/main/architecture/distributed-systems/SKILL.md).

## What comparable Rust implementations reveal

This is a static review of source and tests on the projects' default branches. The outcomes below are inferred from the inspected code. No external test suite or performance benchmark was run.

| Scenario | tommilligan/simple-payments-engine | swstack/payments-engine | serle/pay | Our decision |
|---|---|---|---|---|
| Deposit 100, withdraw 80, dispute the 100, then charge it back | Reversal can leave a negative total | Deposit dispute can reduce available below zero and proceed to chargeback | The dispute fails its available-funds check | Final available and total are −80, held is 0, locked is true |
| Dispute deposits of 100 and 40, charge back the 100, then resolve the 40 | Its client store rejects mutable access after lock | Its account-wide lock check skips the later resolve | Its resolve operation checks the lock | Release the remaining 40 and keep the account locked |
| A resolve names a different client than the owner of an open dispute | A test expects settlement against the transaction owner's account | Lookup uses the named client's transaction map | The processor verifies the original owner | Leave the original owner's hold intact |

**tommilligan/simple-payments-engine.** Its reader/writer entry point makes whole-file accounting tests cheap, including negative chargebacks. The documented choice to ignore the named client on follow-up actions is a useful counterexample. Its report also reaches through two storage accessors. An iterator of summaries hides the same storage decision. [Runner and tests](https://github.com/tommilligan/simple-payments-engine/blob/main/src/lib.rs) · [Action handling](https://github.com/tommilligan/simple-payments-engine/blob/main/src/store/mod.rs) · [Client lock check](https://github.com/tommilligan/simple-payments-engine/blob/main/src/store/client.rs)

**swstack/payments-engine.** Its transaction map on each account gives ownership lookup good locality. Its processing function clones the selected account, including the transaction map, before applying each event. Use the same ownership grouping and mutate the selected account in place. [Account and transaction processing](https://github.com/swstack/payments-engine/blob/main/src/engine/payments.rs)

**serle/pay.** The README specifies deposit-only disputes. In the processor path, both successful deposits and withdrawals are stored as the same two-field record, owner and amount. The dispute path checks the owner and passes the amount to the domain function. The original kind has already been discarded. Keeping only successful deposits in our history makes an ineligible reference impossible to resolve. [Documented policy](https://github.com/serle/pay#business-logic--assumptions) · [Processor](https://github.com/serle/pay/blob/main/src/engine/processor.rs) · [Stored record](https://github.com/serle/pay/blob/main/src/domain/transaction.rs) · [Balance operations and tests](https://github.com/serle/pay/blob/main/src/domain/operations.rs)

## Tests and change locality

| Through this interface | Observable result to verify |
|---|---|
| Engine | With 100 and 40 both disputed, charge back the 100 twice, then resolve the 40. Final summary is available 40, held 0, total 40, locked true. |
| Engine | A withdrawal ID belongs to the correct client and enough funds remain to cover it. A dispute against that ID still leaves every balance unchanged. |
| Engine | A wrong-client resolve leaves the real owner's hold intact. A first declined withdrawal produces a zero-balance account. |
| Engine | A spent deposit can lead to a negative final balance. A resolved deposit can be disputed again. |
| CSV runner | Accept whitespace, both encodings of a missing reference amount, and four-place decimals. A malformed final row produces an error and no output. Compare multi-client output by client ID. |
| CLI | Invoke the binary with an actual path. Assert exit status, CSV on stdout, and errors on stderr. |

If the format changes, update the CSV module. If the lock policy changes, update the account transitions. If storage representation changes, tests through the engine's summary still hold. A future server would need per-client ordering across input sources. For this sequential CLI that stays a design note.

The interface comparison follows [Matt Pocock's codebase design guidance](https://github.com/mattpocock/skills/blob/main/skills/engineering/codebase-design/SKILL.md) and the separation of domain behavior from I/O in the [software architecture guidance](https://claude-plugins.dev/skills/@NeoLabHQ/context-engineering-kit/software-architecture).
