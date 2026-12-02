use std::collections::HashMap;

use crate::account::{Account, AccountSummary, Rejection};
use crate::types::{ClientId, Transaction};

/// Each transaction touches one account. A parallel runner could route clients
/// to separate workers, preserving file order within each account because a
/// withdrawal or dispute depends on the transactions that preceded it.
#[derive(Default)]
pub(crate) struct Engine {
    accounts: HashMap<ClientId, Account>,
}

impl Engine {
    pub(crate) fn apply(
        &mut self,
        client: ClientId,
        transaction: Transaction,
    ) -> Result<(), Rejection> {
        self.accounts.entry(client).or_default().apply(transaction)
    }

    pub(crate) fn summaries(&self) -> impl Iterator<Item = AccountSummary> + '_ {
        self.accounts
            .iter()
            .map(|(&client, account)| account.summary(client))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Amount, TransactionId};
    use Transaction::{Chargeback, Deposit, Dispute, Resolve, Withdrawal};

    fn dollars(whole: i64) -> Amount {
        Amount::from_units(whole * 10_000)
    }

    fn deposit(engine: &mut Engine, client: ClientId, id: TransactionId, whole: i64) {
        engine
            .apply(
                client,
                Deposit {
                    id,
                    amount: dollars(whole),
                },
            )
            .unwrap();
    }

    fn assert_balance(engine: &Engine, client: ClientId, expected: (i128, i128, i128, bool)) {
        let summary = engine.summaries().find(|row| row.client == client).unwrap();
        assert_eq!(
            (
                summary.available.units(),
                summary.held.units(),
                summary.total.units(),
                summary.locked
            ),
            (
                expected.0 * 10_000,
                expected.1 * 10_000,
                expected.2 * 10_000,
                expected.3,
            ),
        );
    }

    #[test]
    fn chargeback_preserves_the_other_hold_for_resolution() {
        let mut engine = Engine::default();
        deposit(&mut engine, 1, 10, 100);
        deposit(&mut engine, 1, 20, 40);
        engine.apply(1, Dispute { id: 10 }).unwrap();
        engine.apply(1, Dispute { id: 20 }).unwrap();

        engine.apply(1, Chargeback { id: 10 }).unwrap();
        assert_balance(&engine, 1, (0, 40, 40, true));
        assert_eq!(
            engine.apply(1, Chargeback { id: 10 }),
            Err(Rejection::NoOpenDispute)
        );
        assert_balance(&engine, 1, (0, 40, 40, true));

        engine.apply(1, Resolve { id: 20 }).unwrap();
        assert_balance(&engine, 1, (40, 0, 40, true));
    }

    #[test]
    fn frozen_accounts_decline_movements_but_accept_new_notices() {
        let mut engine = Engine::default();
        deposit(&mut engine, 1, 10, 100);
        deposit(&mut engine, 1, 20, 40);
        engine.apply(1, Dispute { id: 10 }).unwrap();
        engine.apply(1, Chargeback { id: 10 }).unwrap();

        assert_eq!(
            engine.apply(
                1,
                Deposit {
                    id: 30,
                    amount: dollars(5)
                }
            ),
            Err(Rejection::AccountLocked),
        );
        assert_eq!(
            engine.apply(1, Withdrawal { amount: dollars(1) }),
            Err(Rejection::AccountLocked),
        );
        assert_balance(&engine, 1, (40, 0, 40, true));
        assert_eq!(
            engine.apply(1, Dispute { id: 30 }),
            Err(Rejection::UnknownDeposit)
        );

        engine.apply(1, Dispute { id: 20 }).unwrap();
        assert_balance(&engine, 1, (0, 40, 40, true));
        engine.apply(1, Chargeback { id: 20 }).unwrap();
        assert_balance(&engine, 1, (0, 0, 0, true));
    }

    #[test]
    fn notices_move_funds_once_per_open_dispute() {
        let mut engine = Engine::default();
        deposit(&mut engine, 1, 10, 100);
        engine.apply(1, Dispute { id: 10 }).unwrap();
        assert_eq!(
            engine.apply(1, Dispute { id: 10 }),
            Err(Rejection::DepositNotPosted)
        );
        assert_balance(&engine, 1, (0, 100, 100, false));

        engine.apply(1, Resolve { id: 10 }).unwrap();
        assert_eq!(
            engine.apply(1, Resolve { id: 10 }),
            Err(Rejection::NoOpenDispute)
        );
        assert_balance(&engine, 1, (100, 0, 100, false));

        engine.apply(1, Dispute { id: 10 }).unwrap();
        assert_balance(&engine, 1, (0, 100, 100, false));
        engine.apply(1, Chargeback { id: 10 }).unwrap();

        for (notice, rejection) in [
            (Dispute { id: 10 }, Rejection::DepositNotPosted),
            (Resolve { id: 10 }, Rejection::NoOpenDispute),
            (Chargeback { id: 10 }, Rejection::NoOpenDispute),
        ] {
            assert_eq!(engine.apply(1, notice), Err(rejection));
            assert_balance(&engine, 1, (0, 0, 0, true));
        }
    }

    #[test]
    fn another_client_cannot_settle_the_owners_deposit() {
        let mut engine = Engine::default();
        deposit(&mut engine, 1, 10, 100);
        deposit(&mut engine, 2, 20, 150);
        engine.apply(1, Dispute { id: 10 }).unwrap();

        for notice in [
            Resolve { id: 10 },
            Chargeback { id: 10 },
            Dispute { id: 99 },
        ] {
            assert_eq!(engine.apply(2, notice), Err(Rejection::UnknownDeposit));
            assert_balance(&engine, 1, (0, 100, 100, false));
            assert_balance(&engine, 2, (150, 0, 150, false));
        }
    }
}
