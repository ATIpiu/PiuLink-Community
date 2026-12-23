#[path = "layout.rs"]
mod layout;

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
        assert!(FrameLayout::new(0, 1024, 20).is_none());
        assert!(FrameLayout::new(4093 * 1024, 1024, 20).is_none());
        assert!(FrameLayout::new(10 * 1024, 1024, 256).is_none());
        let protected = FrameLayout::new(1024, 1024, 20).unwrap();
        assert_eq!(protected.repair(1, u32::MAX), (2, 101));
        assert_eq!(protected.repair(3, 2), (2, 34));
        let large = FrameLayout::new(849 * 1024, 1024, 20).unwrap();
        assert_eq!((large.blocks, large.source_per_block), (4, 213));
        assert_eq!(large.repair(213, 2), (41, 19));
    }

    #[test]
    fn high_source_shard_counts_clamp_fec_parity_instead_of_dropping_to_zero() {
        // 4K IDR frame with 213..=252 source shards/block and 20% requested FEC:
        // sources + requested_parity > 255 must clamp parity within GF(2^8) (<= 255 - sources)
        // instead of dropping FEC parity to 0.
        for sources in 213..=252u32 {
            let layout = FrameLayout::new(sources as usize * 4 * 1024, 1024, 20).unwrap();
            let (parity, wire_pct) = layout.repair(sources, 2);
            assert!(
                parity > 0,
                "sources={sources} should keep clamped FEC parity instead of dropping to 0"
            );
            assert!(sources + parity <= 255);
            assert!(wire_pct > 0 && wire_pct <= 20);
            assert_eq!((sources * wire_pct).div_ceil(100), parity);
        }
        // At 255 source shards, no GF(2^8) parity slots remain.
        let max_layout = FrameLayout::new(255 * 4 * 1024, 1024, 20).unwrap();
        assert_eq!(max_layout.repair(255, 2), (0, 0));
    }

    #[test]
    fn repair_percentage_always_reconstructs_exact_parity_count() {
        for percent in [1, 5, 20, 50, 100, 200] {
            for sources in 1..=254u32 {
                let Some(layout) = FrameLayout::new(sources as usize * 1024, 1024, percent) else {
                    continue;
                };
                for minimum in [0, 1, 2, 3, 10, 41, 64, 128, u32::MAX] {
                    let (parity, wire_pct) = layout.repair(sources, minimum);
                    if parity == 0 {
                        assert_eq!(wire_pct, 0);
                    } else {
                        assert!(wire_pct <= 255);
                        assert!(sources + parity <= 255);
                        assert_eq!((sources * wire_pct).div_ceil(100), parity);
                    }
                }
            }
        }
    }
}

impl FrameLayout {
    pub fn new(wire_bytes: usize, shard_size: usize, percent: u32) -> Option<Self> {
        let mut plan = layout::Layout::default();
        if percent > 255
            || !layout::pl_frame_layout(wire_bytes, shard_size, percent, false, &mut plan)
        {
            return None;
        }
        let source_per_block = plan.lengths[0].div_ceil(shard_size);
        let effective_percent = if plan.percentage == 0 && percent > 0 && source_per_block < 255 {
            percent
        } else {
            plan.percentage
        };
        Some(Self {
            blocks: plan.blocks as usize,
            source_per_block,
            percent: effective_percent,
        })
    }

    pub fn repair(&self, sources: u32, minimum: u32) -> (u32, u32) {
        if self.percent == 0 || sources == 0 || sources >= 255 {
            return (0, 0);
        }
        let max_parity = 255 - sources;
        let parity = (sources * self.percent).div_ceil(100);
        if parity > max_parity {
            let mut pct = ((max_parity * 100) / sources).min(self.percent).min(255);
            while pct > 0 && (sources * pct).div_ceil(100) > max_parity {
                pct -= 1;
            }
            return if pct == 0 {
                (0, 0)
            } else {
                ((sources * pct).div_ceil(100), pct)
            };
        }
        // Saturate an impossible minimum at the limits of the code and the
        // eight-bit percentage field, then round the wire percentage up so the
        // receiver derives the exact same Cauchy parity count as the sender.
        let target = minimum.min(max_parity).min(255 * sources / 100);
        if parity < target {
            let mut pct = (target * 100 - 99).div_ceil(sources).min(255);
            while pct > 0 && (sources * pct).div_ceil(100) > max_parity {
                pct -= 1;
            }
            if pct == 0 {
                (0, 0)
            } else {
                ((sources * pct).div_ceil(100), pct)
            }
        } else {
            (parity, self.percent)
        }
    }
}
