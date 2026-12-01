use std::str::FromStr;

pub(crate) type ClientId = u16;
pub(crate) type TransactionId = u32;

const SCALE: i128 = 10_000;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Amount(i64);

impl Amount {
    pub(crate) fn from_units(units: i64) -> Self {
        Self(units)
    }

    pub(crate) fn units(self) -> i128 {
        i128::from(self.0)
    }
}

impl FromStr for Amount {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (negative, magnitude) = match value.as_bytes().first() {
            Some(b'-') => (true, &value[1..]),
            Some(b'+') => (false, &value[1..]),
            _ => (false, value),
        };
        let (whole, fraction) = magnitude.split_once('.').unwrap_or((magnitude, ""));
        if (whole.is_empty() && fraction.is_empty())
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|byte| byte.is_ascii_digit())
        {
            return Err("amount must be a decimal");
        }
        if fraction.len() > 4 {
            return Err("amount has more than four decimal places");
        }

        let whole = if whole.is_empty() {
            0
        } else {
            whole.parse::<i64>().map_err(|_| "amount is out of range")?
        };
        let fraction_units = fraction
            .bytes()
            .zip([1000, 100, 10, 1])
            .map(|(byte, place)| i128::from(byte - b'0') * place)
            .sum::<i128>();
        let units = i128::from(whole) * SCALE + fraction_units;
        let signed = if negative { -units } else { units };
        i64::try_from(signed)
            .map(Self::from_units)
            .map_err(|_| "amount is out of range")
    }
}

pub(crate) fn format_units(units: i128) -> String {
    let sign = if units < 0 { "-" } else { "" };
    let magnitude = units.unsigned_abs();
    let scale = SCALE as u128;
    format!("{sign}{}.{:04}", magnitude / scale, magnitude % scale)
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Transaction {
    Deposit { id: TransactionId, amount: Amount },
    Withdrawal { amount: Amount },
    Dispute { id: TransactionId },
    Resolve { id: TransactionId },
    Chargeback { id: TransactionId },
}
