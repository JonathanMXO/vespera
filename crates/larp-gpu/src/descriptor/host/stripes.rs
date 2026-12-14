//! View heaps default to mode 2, samplers to the 64 original locks.
//! LARP_DESCRIPTOR_STRIPES selects the mapping once per heap. Modes 1 and 2
//! hash into up to 1024 and 16384 cache lines (64 KiB and 1 MiB) respectively.
//! Full mode-2 tables use additional hash bits within the same line.

// Adapted from Darner 710852a (descriptor/host.rs), based on ReVIctory
// 74ff043. The mapping is fixed for each heap's entire lifetime. Every
// reader, writer, eviction check and try-lock must choose the same stripe.
pub(super) struct Stripes {
    bits: u32,
    hash: bool,
}
impl Stripes {
    pub(super) fn new(count: usize, mode: u8) -> Self {
        let cap = match mode {
            1 => 10,
            2 => 14,
            _ => 6,
        };
        let bits = count
            .min(1 << cap)
            .next_power_of_two()
            .trailing_zeros()
            .clamp(6, cap);
        Self {
            bits,
            hash: cap != 6,
        }
    }
    pub(super) fn len(&self) -> usize {
        1usize << self.bits
    }
    #[inline]
    pub(super) fn location(&self, index: u32) -> (usize, usize) {
        // Keep legacy/small tables identical. With 14 bits the upper bits
        // locate the same block as before, the next three select its lock.
        if self.bits == 14 {
            let key = (index.wrapping_mul(0x9e37_79b1) >> 15) as usize;
            (key >> 3, key & (super::LOCKS_PER_STRIPE - 1))
        } else {
            (self.at(index), 0)
        }
    }
    #[inline]
    pub(super) fn at(&self, index: u32) -> usize {
        if self.hash {
            (index.wrapping_mul(0x9e37_79b1) >> (32 - self.bits)) as usize
        } else {
            index as usize & 63
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn descriptor_stripes_are_bounded_and_spread_regular_strides() {
        for size in [0, 1, 63, 128, 4096, 1000000, u32::MAX as usize] {
            for mode in [0, 1, 2] {
                let map = Stripes::new(size, mode);
                assert!((64..=16384).contains(&map.len()));
                for i in 0..10000 {
                    assert!(map.at(i) < map.len());
                    let (block, lane) = map.location(i);
                    assert_eq!(block, map.at(i));
                    assert!(lane < super::super::LOCKS_PER_STRIPE);
                    if map.len() < 16384 {
                        assert_eq!(lane, 0);
                    }
                }
                if mode == 0 {
                    assert_eq!(map.at(128), 0);
                }
            }
        }
        let m = Stripes::new(1 << 20, 2);
        assert!(
            (0..256)
                .map(|i| m.at(i * 64))
                .collect::<std::collections::HashSet<_>>()
                .len()
                > 200
        );
    }

    #[test]
    fn zero_and_unknown_modes_keep_the_original_mapping() {
        for mode in [0, 3, 255] {
            let m = Stripes::new(1_000_000, mode);
            assert_eq!(m.len(), 64);
            for i in [0, 1, 63, 64, 999_999, u32::MAX] {
                assert_eq!(m.at(i), i as usize & 63);
            }
        }
        assert_eq!(Stripes::new(1_000_000, 1).len(), 1024);
        assert_eq!(Stripes::new(1_000_000, 2).len(), 16384);
    }
}
