use std::{fmt, str::FromStr};

#[derive(Debug, thiserror::Error)]
pub(crate) enum AmountParseError {
    #[error("amount must be a decimal")]
    InvalidDecimal,
    #[error("amount has more than four decimal places")]
    ExcessPrecision,
    #[error("amount is out of range")]
    OutOfRange,
}

pub(crate) type ClientId = u16;
pub(crate) type TransactionId = u32;

const DECIMAL_PLACES: usize = 4;
const SCALE: u128 = 10u128.pow(DECIMAL_PLACES as u32);

// Requests fit in i64. Summaries use i128 because they combine many requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Amount<Units = i64>(Units);

impl<Units> Amount<Units> {
    pub(crate) fn from_units(units: Units) -> Self {
        Self(units)
    }

    pub(crate) fn units(self) -> Units {
        self.0
    }
}

impl FromStr for Amount {
    type Err = AmountParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
        let digits = whole.strip_prefix(['+', '-']).unwrap_or(whole);
        if digits.is_empty() && fraction.is_empty()
            || !digits
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return Err(AmountParseError::InvalidDecimal);
        }
        if fraction.len() > DECIMAL_PLACES {
            return Err(AmountParseError::ExcessPrecision);
        }

        // Removing the decimal point and padding the fraction gives exact signed units.
        format!("{whole}{fraction:0<DECIMAL_PLACES$}")
            .parse::<i64>()
            .map(Self::from_units)
            .map_err(|_| AmountParseError::OutOfRange)
    }
}

impl<Units: Copy + Into<i128>> fmt::Display for Amount<Units> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let units = self.0.into();
        let sign = if units < 0 { "-" } else { "" };
        let magnitude = units.unsigned_abs();
        let whole = magnitude / SCALE;
        let fraction = magnitude % SCALE;
        write!(f, "{sign}{whole}.{fraction:0DECIMAL_PLACES$}")
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Transaction {
    Deposit { id: TransactionId, amount: Amount },
    Withdrawal { amount: Amount },
    Dispute { id: TransactionId },
    Resolve { id: TransactionId },
    Chargeback { id: TransactionId },
}
