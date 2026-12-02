use std::collections::HashMap;

use crate::types::{Amount, ClientId, Transaction, TransactionId};

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Rejection {
    #[error("amount must be positive")]
    NonPositiveAmount,
    #[error("insufficient available funds")]
    InsufficientFunds,
    #[error("account is locked")]
    AccountLocked,
    #[error("unknown deposit for this client")]
    UnknownDeposit,
    #[error("only a posted deposit can be disputed")]
    DepositNotPosted,
    #[error("deposit has no open dispute")]
    NoOpenDispute,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AccountSummary {
    pub(crate) client: ClientId,
    pub(crate) available: Amount<i128>,
    pub(crate) held: Amount<i128>,
    pub(crate) total: Amount<i128>,
    pub(crate) locked: bool,
}

#[derive(Default)]
pub(crate) struct Account {
    // At most 2^32 original transactions, each worth fewer than 2^63 units.
    // Even the sum of all their magnitudes fits in i128.
    available: i128,
    held: i128,
    locked: bool,
    deposits: HashMap<TransactionId, Deposit>,
}

impl Account {
    pub(crate) fn summary(&self, client: ClientId) -> AccountSummary {
        AccountSummary {
            client,
            available: Amount::from_units(self.available),
            held: Amount::from_units(self.held),
            total: Amount::from_units(self.available + self.held),
            locked: self.locked,
        }
    }

    pub(crate) fn apply(&mut self, transaction: Transaction) -> Result<(), Rejection> {
        match transaction {
            Transaction::Deposit { id, amount } => {
                let units = self.validate_payment(amount)?;
                self.deposits.insert(
                    id,
                    Deposit {
                        amount,
                        state: DepositState::Posted,
                    },
                );
                self.available += units;
            }
            Transaction::Withdrawal { amount } => {
                let units = self.validate_payment(amount)?;
                if self.available < units {
                    return Err(Rejection::InsufficientFunds);
                }
                self.available -= units;
            }
            Transaction::Dispute { id } => {
                let deposit = self.deposit_mut(id)?;
                if deposit.state != DepositState::Posted {
                    return Err(Rejection::DepositNotPosted);
                }
                deposit.state = DepositState::Disputed;
                let units = i128::from(deposit.amount.units());
                // A dispute holds the original deposit even if the client spent it.
                self.available -= units;
                self.held += units;
            }
            Transaction::Resolve { id } => {
                let deposit = self.disputed_deposit_mut(id)?;
                deposit.state = DepositState::Posted;
                let units = i128::from(deposit.amount.units());
                self.available += units;
                self.held -= units;
            }
            Transaction::Chargeback { id } => {
                let deposit = self.disputed_deposit_mut(id)?;
                deposit.state = DepositState::ChargedBack;
                self.held -= i128::from(deposit.amount.units());
                self.locked = true;
            }
        }
        Ok(())
    }

    fn validate_payment(&self, amount: Amount) -> Result<i128, Rejection> {
        if self.locked {
            return Err(Rejection::AccountLocked);
        }
        if amount.units() <= 0 {
            return Err(Rejection::NonPositiveAmount);
        }
        Ok(i128::from(amount.units()))
    }

    fn deposit_mut(&mut self, id: TransactionId) -> Result<&mut Deposit, Rejection> {
        self.deposits.get_mut(&id).ok_or(Rejection::UnknownDeposit)
    }

    fn disputed_deposit_mut(&mut self, id: TransactionId) -> Result<&mut Deposit, Rejection> {
        let deposit = self.deposit_mut(id)?;
        if deposit.state != DepositState::Disputed {
            return Err(Rejection::NoOpenDispute);
        }
        Ok(deposit)
    }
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
