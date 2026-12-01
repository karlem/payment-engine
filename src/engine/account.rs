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
pub(super) struct Account {
    balances: Balances,
    locked: bool,
    deposits: HashMap<TransactionId, Deposit>,
}

impl Account {
    pub(super) fn summary(&self, client: ClientId) -> AccountSummary {
        AccountSummary {
            client,
            available: self.balances.available,
            held: self.balances.held,
            total: self.balances.available + self.balances.held,
            locked: self.locked,
        }
    }

    pub(super) fn apply(&mut self, transaction: Transaction) -> Result<(), Rejection> {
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
