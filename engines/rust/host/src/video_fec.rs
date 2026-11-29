/// GameStream carries a two-bit block number and ten bits for the source count.
/// Reed-Solomon over GF(256) allows at most 255 source and repair shards total.
pub struct FrameLayout {
    pub blocks: usize,
    pub source_per_block: usize,
    pub percent: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_and_unrepresentable_minimums() {
        assert!(FrameLayout::new(0, 20).is_none());
        assert!(FrameLayout::new(4093, 20).is_none());
        assert!(FrameLayout::new(10, 256).is_none());
        let protected = FrameLayout::new(1, 20).unwrap();
        assert_eq!(protected.repair(1, u32::MAX), (2, 200));
        let large = FrameLayout::new(849, 20).unwrap();
        assert_eq!((large.blocks, large.source_per_block), (4, 213));
        assert_eq!(large.repair(213, 2), (0, 0));
    }
}

impl FrameLayout {
    pub fn new(source_packets: usize, percent: u32) -> Option<Self> {
        if source_packets == 0 || percent > 255 {
            return None;
        }
        let protected_capacity = 25500 / (100 + percent as usize);
        let needed = source_packets.div_ceil(protected_capacity);
        let blocks = needed.min(4);
        let source_per_block = source_packets.div_ceil(blocks);
        if source_per_block > 1023 {
            return None;
        }
        Some(Self {
            blocks,
            source_per_block,
            percent: if needed > 4 { 0 } else { percent },
        })
    }

    pub fn repair(&self, sources: u32, minimum: u32) -> (u32, u32) {
        if self.percent == 0 {
            return (0, 0);
        }
        let parity = (sources * self.percent).div_ceil(100);
        // Saturate an impossible minimum at the limits of the code and the
        // eight-bit percentage field instead of overflowing the wire header.
        let minimum = minimum.min(255 - sources).min(255 * sources / 100);
        if parity < minimum {
            (minimum, minimum * 100 / sources)
        } else {
            (parity, self.percent)
        }
    }
}
