//! `SizeConverter`, `CommonSizeConvertConfigs`, `SupportedSizeUnits` and
//! `convertPositiveBytesToHumanReadable`: sizes in the `sizeUnit` of the settings and speeds in
//! its `speedUnit` (`LocalSizeUnit`, `LocalSpeedUnit`), binary or decimal, bytes or bits.

use std::sync::atomic::{AtomicU8, Ordering};

/// `SupportedSizeUnits`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    BinaryBytes,
    DecimalBytes,
    BinaryBits,
    DecimalBits,
}

impl Unit {
    /// The id in `appSettings.json`; an unknown one is the default, `BinaryBytes`.
    pub fn from_id(id: &str) -> Unit {
        match id {
            "DecimalBytes" => Unit::DecimalBytes,
            "BinaryBits" => Unit::BinaryBits,
            "DecimalBits" => Unit::DecimalBits,
            _ => Unit::BinaryBytes,
        }
    }

    fn bits(self) -> bool {
        matches!(self, Unit::BinaryBits | Unit::DecimalBits)
    }

    fn binary(self) -> bool {
        matches!(self, Unit::BinaryBytes | Unit::BinaryBits)
    }

    fn index(self) -> u8 {
        self as u8
    }

    fn from_index(i: u8) -> Unit {
        match i {
            1 => Unit::DecimalBytes,
            2 => Unit::BinaryBits,
            3 => Unit::DecimalBits,
            _ => Unit::BinaryBytes,
        }
    }
}

static SIZE_UNIT: AtomicU8 = AtomicU8::new(0);
static SPEED_UNIT: AtomicU8 = AtomicU8::new(0);

/// `sizeUnit` and `speedUnit` of the settings, at start and after a change.
pub fn set(size: Unit, speed: Unit) {
    SIZE_UNIT.store(size.index(), Ordering::Relaxed);
    SPEED_UNIT.store(speed.index(), Ordering::Relaxed);
}

pub fn size_unit() -> Unit {
    Unit::from_index(SIZE_UNIT.load(Ordering::Relaxed))
}

pub fn speed_unit() -> Unit {
    Unit::from_index(SPEED_UNIT.load(Ordering::Relaxed))
}

/// `convertPositiveBytesToSizeUnit` with `formatedValue(DefaultFormat)` (`#.##`, half even):
/// the value and the unit (`1.91`, `MiB`); `None` for a negative (unknown) size.
pub fn split(bytes: i64, unit: Unit) -> Option<(String, String)> {
    if bytes < 0 {
        return None;
    }
    let value = if unit.bits() {
        bytes as f64 * 8.0
    } else {
        bytes as f64
    };
    let base: i64 = if unit.binary() { 1024 } else { 1000 };
    // `bestFactor`: the largest factor not above the whole value; none for zero.
    let whole = value as i64;
    let factor = (0..=4u32)
        .rev()
        .find(|f| whole != 0 && base.pow(*f) <= whole)
        .unwrap_or(0);
    let shown = if factor == 0 {
        value
    } else {
        value / base.pow(factor) as f64
    };
    let prefix = if unit.binary() {
        ["", "Ki", "Mi", "Gi", "Ti"]
    } else {
        ["", "K", "M", "G", "T"]
    };
    let text = format!("{shown:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    let base_size = if unit.bits() { "b" } else { "B" };
    Some((text, format!("{}{base_size}", prefix[factor as usize])))
}

/// `convertPositiveSizeToHumanReadable` in the size unit: `292.97 KiB`, `Bilinmiyor` when unknown.
pub fn size_text(bytes: i64) -> String {
    match split(bytes, size_unit()) {
        Some((v, u)) => format!("{v} {u}"),
        None => crate::tr::t("unknown").into(),
    }
}

/// `convertPositiveSpeedToHumanReadable` in the speed unit: `1.91 MiB/s`, `-` when unknown.
pub fn speed_text(bytes_per_second: i64) -> String {
    match split(bytes_per_second, speed_unit()) {
        Some((v, u)) => format!("{v} {u}/s"),
        None => "-".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bytes: i64, unit: Unit) -> String {
        let (v, u) = split(bytes, unit).unwrap();
        format!("{v} {u}")
    }

    #[test]
    fn units_as_kotlin() {
        assert_eq!(text(0, Unit::BinaryBytes), "0 B");
        assert_eq!(text(300_000, Unit::BinaryBytes), "292.97 KiB");
        assert_eq!(text(300_000, Unit::DecimalBytes), "300 KB");
        assert_eq!(text(2_000_000, Unit::DecimalBytes), "2 MB");
        assert_eq!(text(999, Unit::DecimalBytes), "999 B");
        assert_eq!(text(1_000, Unit::BinaryBits), "7.81 Kib");
        assert_eq!(text(1_000, Unit::DecimalBits), "8 Kb");
        assert_eq!(text(125_000_000, Unit::DecimalBits), "1 Gb");
        assert_eq!(text(1 << 40, Unit::BinaryBytes), "1 TiB");
        assert_eq!(text(5 << 50, Unit::BinaryBytes), "5120 TiB");
        assert!(split(-1, Unit::BinaryBytes).is_none());
        assert_eq!(Unit::from_id("nonsense"), Unit::BinaryBytes);
    }
}
