use std::collections::HashMap;

use crate::types::{Amount, ClientId, Transaction, TransactionId};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Rejection {
    NonPositiveAmount,
    InsufficientFunds,
    AccountLocked,
    UnknownDeposit,
    DepositNotPosted,
    NoOpenDispute,
    BalanceOverflow,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AccountSummary {
    pub(crate) client: ClientId,
    pub(crate) available: i128,
    pub(crate) held: i128,
    pub(crate) total: i128,
    pub(crate) locked: bool,
}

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
            .map(|(&client, account)| AccountSummary {
                client,
                available: account.balances.available,
                held: account.balances.held,
                total: account.balances.available + account.balances.held,
                locked: account.locked,
            })
    }
}

#[derive(Default)]
struct Account {
    balances: Balances,
    locked: bool,
    deposits: HashMap<TransactionId, Deposit>,
}

impl Account {
    fn apply(&mut self, transaction: Transaction) -> Result<(), Rejection> {
        match transaction {
            Transaction::Deposit { id, amount } => {
                let units = self.unlocked_request(amount)?;
                self.balances.move_funds(units, 0)?;
                self.deposits.insert(
                    id,
                    Deposit {
                        amount,
                        state: DepositState::Posted,
                    },
                );
            }
            Transaction::Withdrawal { amount } => {
                let units = self.unlocked_request(amount)?;
                if self.balances.available < units {
                    return Err(Rejection::InsufficientFunds);
                }
                self.balances.move_funds(-units, 0)?;
            }
            Transaction::Dispute { id } => {
                let deposit = self
                    .deposits
                    .get_mut(&id)
                    .ok_or(Rejection::UnknownDeposit)?;
                if deposit.state != DepositState::Posted {
                    return Err(Rejection::DepositNotPosted);
                }
                let units = deposit.amount.units();
                self.balances.move_funds(-units, units)?;
                deposit.state = DepositState::Disputed;
            }
            Transaction::Resolve { id } => self.settle(id, Settlement::Release)?,
            Transaction::Chargeback { id } => self.settle(id, Settlement::Reverse)?,
        }
        Ok(())
    }

    fn unlocked_request(&self, amount: Amount) -> Result<i128, Rejection> {
        if self.locked {
            return Err(Rejection::AccountLocked);
        }
        let units = amount.units();
        if units <= 0 {
            return Err(Rejection::NonPositiveAmount);
        }
        Ok(units)
    }

    fn settle(&mut self, id: TransactionId, settlement: Settlement) -> Result<(), Rejection> {
        let deposit = self
            .deposits
            .get_mut(&id)
            .ok_or(Rejection::UnknownDeposit)?;
        if deposit.state != DepositState::Disputed {
            return Err(Rejection::NoOpenDispute);
        }
        let units = deposit.amount.units();
        match settlement {
            Settlement::Release => {
                self.balances.move_funds(units, -units)?;
                deposit.state = DepositState::Posted;
            }
            Settlement::Reverse => {
                self.balances.move_funds(0, -units)?;
                deposit.state = DepositState::ChargedBack;
                self.locked = true;
            }
        }
        Ok(())
    }
}

enum Settlement {
    Release,
    Reverse,
}

struct Deposit {
    amount: Amount,
    state: DepositState,
}

#[derive(PartialEq, Eq)]
enum DepositState {
    Posted,
    Disputed,
    ChargedBack,
}

#[derive(Default)]
struct Balances {
    available: i128,
    held: i128,
}

impl Balances {
    fn move_funds(&mut self, available_delta: i128, held_delta: i128) -> Result<(), Rejection> {
        let available = self
            .available
            .checked_add(available_delta)
            .ok_or(Rejection::BalanceOverflow)?;
        let held = self
            .held
            .checked_add(held_delta)
            .ok_or(Rejection::BalanceOverflow)?;
        // Validate the derived total before committing either balance.
        available
            .checked_add(held)
            .ok_or(Rejection::BalanceOverflow)?;
        self.available = available;
        self.held = held;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                summary.available,
                summary.held,
                summary.total,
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
