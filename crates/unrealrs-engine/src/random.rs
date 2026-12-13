//! The world's random numbers: a small seedable generator (PCG32, the
//! XSH-RR variant of M. E. O'Neill's permuted congruential generators), so
//! gameplay that Unreal makes random, such as `ChoosePlayerStart`, is
//! repeatable here. The same seed gives the same numbers on every platform.

/// The multiplier of PCG32's 64-bit linear congruential step.
const MULTIPLIER: u64 = 6_364_136_223_846_793_005;
/// The increment (any odd number; this is PCG's default stream).
const INCREMENT: u64 = 1_442_695_040_888_963_407;

/// A deterministic random stream (PCG32), seeded with [`RandomStream::new`]
/// or the scene setting `set seed=<n>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RandomStream {
    seed: u64,
    state: u64,
    increment: u64,
}

impl Default for RandomStream {
    fn default() -> Self {
        Self::new(0)
    }
}

impl RandomStream {
    /// A stream starting from `seed` (PCG32's seeding: one step, add the
    /// seed, one step).
    pub fn new(seed: u64) -> Self {
        Self::with_increment(seed, INCREMENT)
    }

    fn with_increment(seed: u64, increment: u64) -> Self {
        let mut stream = Self {
            seed,
            state: 0,
            increment,
        };
        stream.next_u32();
        stream.state = stream.state.wrapping_add(seed);
        stream.next_u32();
        stream
    }

    /// The seed this stream started from.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The next 32 random bits.
    pub fn next_u32(&mut self) -> u32 {
        let old = self.state;
        self.state = old.wrapping_mul(MULTIPLIER).wrapping_add(self.increment);
        let xorshifted = (((old >> 18) ^ old) >> 27) as u32;
        let rot = (old >> 59) as u32;
        xorshifted.rotate_right(rot)
    }

    /// A uniform integer in `0..n` (0 when `n` is 0), without modulo bias.
    pub fn below(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        // Reject the top values that would favour the low results.
        let threshold = n.wrapping_neg() % n;
        loop {
            let r = self.next_u32();
            if r >= threshold {
                return r % n;
            }
        }
    }

    /// A uniform number in `[0, 1)` (`FMath::FRand`'s range).
    pub fn fraction(&mut self) -> f64 {
        f64::from(self.next_u32()) / 4_294_967_296.0
    }

    /// A uniform number in `[min, max)`.
    pub fn range(&mut self, min: f64, max: f64) -> f64 {
        min + (max - min) * self.fraction()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_pcg32_reference_output() {
        // pcg32_srandom(42, 54) (increment 54 * 2 + 1) in the PCG reference.
        let mut r = RandomStream::with_increment(42, 109);
        let first: Vec<u32> = (0..6).map(|_| r.next_u32()).collect();
        assert_eq!(
            first,
            [0xa15c02b7, 0x7b47f409, 0xba1d3330, 0x83d2f293, 0xbfa4784b, 0xcbed606e]
        );
        let mut a = RandomStream::new(42);
        let mut b = RandomStream::new(42);
        let xs: Vec<u32> = (0..8).map(|_| a.next_u32()).collect();
        let ys: Vec<u32> = (0..8).map(|_| b.next_u32()).collect();
        assert_eq!(xs, ys);
        assert_ne!(RandomStream::new(43).next_u32(), xs[0]);
    }

    #[test]
    fn below_stays_in_range_and_reaches_every_value() {
        let mut r = RandomStream::new(7);
        let mut seen = [0u32; 5];
        for _ in 0..1000 {
            seen[r.below(5) as usize] += 1;
        }
        assert!(seen.iter().all(|&c| c > 150), "{seen:?}");
        assert_eq!(r.below(0), 0);
        assert_eq!(r.below(1), 0);
    }

    #[test]
    fn fraction_is_in_the_unit_interval() {
        let mut r = RandomStream::default();
        for _ in 0..1000 {
            let f = r.fraction();
            assert!((0.0..1.0).contains(&f));
            let g = r.range(-2.0, 3.0);
            assert!((-2.0..3.0).contains(&g));
        }
    }
}
