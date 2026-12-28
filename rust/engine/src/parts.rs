//! Byte ranges of an HTTP download: `RangedPart`, `splitToRange` and `PartSplitSupport`.
//! Positions are `i64` like Kotlin's `Long`: a blind part that read nothing ends with
//! `to = -1`, and Kotlin counts that as completed.

/// `PartSplitSupport.SAFE_ZONE_SIZE`: how far ahead a part reserves bytes it may read, so a
/// split never cuts into data already on its way.
pub const SAFE_ZONE_SIZE: i64 = 128 * 8192;

/// `RangedPart` plus the state of its `PartSplitSupport` and `PartDownloader`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangedPart {
    pub from: i64,
    /// Inclusive end; `None` for a blind part (unknown length).
    pub to: Option<i64>,
    pub current: i64,
    /// The last byte this part may read without extending; starts at `current - 1`.
    pub(crate) safe_zone: i64,
    pub(crate) active: bool,
    pub(crate) injured: bool,
}

impl RangedPart {
    pub fn new(from: i64, to: Option<i64>) -> Self {
        RangedPart {
            from,
            to,
            current: from,
            safe_zone: from - 1,
            active: false,
            injured: false,
        }
    }

    pub fn how_much_proceed(&self) -> i64 {
        self.current - self.from
    }

    pub fn remaining_length(&self) -> Option<i64> {
        self.to.map(|to| to - self.current + 1)
    }

    pub fn is_completed(&self) -> bool {
        self.to.is_some_and(|to| self.current == to + 1)
    }

    pub fn is_blind(&self) -> bool {
        self.to.is_none()
    }

    pub(crate) fn reset_current(&mut self) {
        self.current = self.from;
    }

    pub(crate) fn set_blind_as_completed(&mut self) {
        self.to = Some(self.current - 1);
    }

    fn remaining_safe(&self) -> i64 {
        (self.safe_zone + 1 - self.current).max(0)
    }

    fn extend_safe_zone(&mut self) -> bool {
        let remaining = self.remaining_length().unwrap_or(i64::MAX);
        if remaining == 0 {
            return false;
        }
        let old = self.safe_zone;
        let grown = old
            .saturating_add(remaining.min(SAFE_ZONE_SIZE))
            .min(self.to.unwrap_or(i64::MAX));
        if old == grown {
            return false;
        }
        self.safe_zone = grown;
        true
    }

    /// `howMuchCanRead(expandToBufferSize = buffer, tryToExtendSafeZone = true)`.
    pub(crate) fn how_much_can_read(&mut self, buffer: i64) -> i64 {
        let remaining = self.remaining_safe();
        if remaining < buffer && self.extend_safe_zone() {
            return self.remaining_safe();
        }
        remaining
    }

    fn divide_delta(delta: i64) -> i64 {
        delta / 2 + delta % 2
    }

    /// `canSplit`.
    pub(crate) fn can_split(&self, min_part_size: i64) -> bool {
        let Some(to) = self.to else { return false };
        Self::divide_delta(to - self.safe_zone) >= min_part_size
    }

    /// `splitPart`: cut the part after its safe zone and return the new tail part.
    pub(crate) fn split(&mut self, min_part_size: i64) -> Option<RangedPart> {
        if !self.can_split(min_part_size) {
            return None;
        }
        let to = self.to?;
        let safe_zone_to_end = self.safe_zone + Self::divide_delta(to - self.safe_zone);
        if safe_zone_to_end + 1 > to {
            return None;
        }
        let tail = RangedPart::new(safe_zone_to_end + 1, Some(to));
        self.to = Some(safe_zone_to_end);
        Some(tail)
    }
}

/// `splitToRange`: at most `max_part_count` parts, none smaller than `min_part_size`, the
/// first `size % count` parts one byte longer.
pub fn split_to_range(size: i64, min_part_size: i64, max_part_count: i64) -> Result<Vec<(i64, i64)>, String> {
    if size < 1 {
        return Err(format!("size must be >=1 passed :{size}"));
    }
    if min_part_size < 1 {
        return Err(format!("minPartSize must be >=1 passed :{min_part_size}"));
    }
    if max_part_count < 1 {
        return Err(format!("maxPartCount must be >=1 passed :{max_part_count}"));
    }
    let min_parts = (size + min_part_size - 1) / min_part_size;
    let count = max_part_count.min(min_parts);
    let ideal = size / count;
    let mut ranges = Vec::with_capacity(count as usize);
    let mut start = 0;
    for i in 1..=count {
        let mut end = start + ideal - 1;
        if i <= size % count {
            end += 1;
        }
        ranges.push((start, end));
        start = end + 1;
    }
    Ok(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_kotlin() {
        assert_eq!(
            split_to_range(2_000_000, 512 * 1024, 8).unwrap(),
            vec![
                (0, 499_999),
                (500_000, 999_999),
                (1_000_000, 1_499_999),
                (1_500_000, 1_999_999)
            ]
        );
        assert_eq!(
            split_to_range(10, 3, 8).unwrap(),
            vec![(0, 2), (3, 5), (6, 7), (8, 9)]
        );
        assert_eq!(split_to_range(1, 512, 8).unwrap(), vec![(0, 0)]);
        assert!(split_to_range(0, 512, 8).is_err());
    }

    #[test]
    fn safe_zone_and_split() {
        let mut p = RangedPart::new(0, Some(9_999_999));
        assert_eq!(p.how_much_can_read(8192), SAFE_ZONE_SIZE);
        p.current = 8192;
        let tail = p.split(512 * 1024).unwrap();
        // safe zone 1048575, delta 8951424, half 4475712.
        assert_eq!(p.to, Some(1_048_575 + 4_475_712));
        assert_eq!(tail.from, 1_048_575 + 4_475_712 + 1);
        assert_eq!(tail.to, Some(9_999_999));
        let small = RangedPart::new(0, Some(524_287));
        assert!(!small.can_split(512 * 1024));
    }

    #[test]
    fn completion() {
        let mut p = RangedPart::new(10, Some(19));
        assert_eq!(p.remaining_length(), Some(10));
        p.current = 20;
        assert!(p.is_completed());
        let mut blind = RangedPart::new(0, None);
        blind.current = 5;
        blind.set_blind_as_completed();
        assert!(blind.is_completed());
        // Kotlin: to = -1, current 0 == to + 1.
        let mut empty = RangedPart::new(0, None);
        empty.set_blind_as_completed();
        assert!(empty.is_completed());
    }
}
