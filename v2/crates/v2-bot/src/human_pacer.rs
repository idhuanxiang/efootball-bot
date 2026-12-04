//! 拟人节奏器：C# `HumanPacer` 的 Rust 移植。
//!
//! 对照基线：`src/EfootballBot/Core/Input/HumanPacer.cs`。
//! 采样值 = base × exp(N(0, σ))，中位数恰为 base、右偏长尾；
//! 相邻采样带 AR(1) 惯性（φ=0.35）；另以小概率插入 0.3~0.9 秒的
//! 「犹豫」停顿。无 rand 依赖：xorshift64* + Box–Muller。

/// 默认离散度：σ=0.32 时单键 130ms 的实际分布约 70~270ms。
pub const DEFAULT_SIGMA: f64 = 0.32;
/// 每次按键插入「犹豫」的概率（约每 50 次操作一次）。
pub const DEFAULT_HESITATION_PROBABILITY: f64 = 0.02;
/// 相邻采样之间的「惯性」φ（AR(1) 自相关系数）。
pub const DEFAULT_MOMENTUM: f64 = 0.35;

/// 拟人节奏器（可播种，便于单测复现分布）。
#[derive(Debug, Clone)]
pub struct HumanPacer {
    sigma: f64,
    hesitation_p: f64,
    momentum: f64,
    state: u64,
    spare: Option<f64>,
    last_z: f64,
    has_z: bool,
}

impl Default for HumanPacer {
    fn default() -> Self {
        Self::with_system_seed()
    }
}

impl HumanPacer {
    /// 新建（默认参数，系统时间播种）。
    #[must_use]
    pub fn with_system_seed() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            | 1;
        Self::with_seed(seed)
    }

    /// 新建（默认参数，固定种子——单测用）。
    #[must_use]
    pub fn with_seed(seed: u64) -> Self {
        Self {
            sigma: DEFAULT_SIGMA,
            hesitation_p: DEFAULT_HESITATION_PROBABILITY,
            momentum: DEFAULT_MOMENTUM,
            state: seed | 1,
            spare: None,
            last_z: 0.0,
            has_z: false,
        }
    }

    /// 自定义参数（σ / 犹豫概率 / 惯性均钳制到 C# 同款范围）。
    #[must_use]
    pub fn with_params(sigma: f64, hesitation_p: f64, momentum: f64, seed: u64) -> Self {
        let mut p = Self::with_seed(seed);
        p.sigma = sigma.clamp(0.05, 1.0);
        p.hesitation_p = hesitation_p.clamp(0.0, 1.0);
        p.momentum = momentum.clamp(0.0, 0.95);
        p
    }

    fn next_u64(&mut self) -> u64 {
        // xorshift64*。
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn next_f64(&mut self) -> f64 {
        // [0, 1)。
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// 标准正态采样（Box–Muller，带 spare 缓存）。
    fn normal(&mut self) -> f64 {
        if let Some(z) = self.spare.take() {
            return z;
        }
        let u1 = 1.0 - self.next_f64(); // 避开 log(0)
        let u2 = self.next_f64();
        let r = (-2.0 * u1.ln()).sqrt();
        let t = 2.0 * std::f64::consts::PI * u2;
        self.spare = Some(r * t.cos());
        r * t.sin()
    }

    /// 带惯性的标准正态采样：AR(1) 递推，方差保持为 1。
    fn next_z(&mut self) -> f64 {
        let z = self.normal();
        let z = if self.momentum > 0.0 && self.has_z {
            self.momentum * self.last_z + (1.0 - self.momentum * self.momentum).sqrt() * z
        } else {
            z
        };
        self.last_z = z;
        self.has_z = true;
        z
    }

    /// 以 `base_ms` 为中位数采样一个拟人延迟。
    /// 下限取 floor 与 base 的较小者，上限取 cap 与 base 的较大者（C# 同款）。
    #[must_use]
    pub fn sample(&mut self, base_ms: i64, floor_ms: i64, cap_ms: i64) -> u64 {
        if base_ms <= 0 {
            return 0;
        }
        let ms = (base_ms as f64 * (self.next_z() * self.sigma).exp()).round() as i64;
        ms.clamp(floor_ms.min(base_ms), cap_ms.max(base_ms)).max(0) as u64
    }

    /// 在 [min_ms, max_ms] 内取值：以几何中位数 √(min·max) 为中心对数正态采样。
    #[must_use]
    pub fn sample_range(&mut self, min_ms: i64, max_ms: i64) -> u64 {
        let (lo, hi) = if min_ms <= max_ms {
            (min_ms, max_ms)
        } else {
            (max_ms, min_ms)
        };
        if hi <= lo {
            return lo.max(0) as u64;
        }
        let mid = ((lo as f64) * (hi as f64)).sqrt();
        let ms = (mid * (self.next_z() * self.sigma).exp()).round() as i64;
        ms.clamp(lo, hi).max(0) as u64
    }

    /// 本次操作前是否插入一次「犹豫」。
    pub fn roll_hesitation(&mut self) -> bool {
        self.next_f64() < self.hesitation_p
    }

    /// 「犹豫」停顿时长（300~900ms 几何中心采样）。
    #[must_use]
    pub fn hesitation_ms(&mut self) -> u64 {
        self.sample_range(300, 900)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_stays_in_bounds_and_median_near_base() {
        let mut p = HumanPacer::with_seed(12345);
        let mut samples = Vec::new();
        for _ in 0..2000 {
            let v = p.sample(130, 40, 4000);
            assert!((40..=4000).contains(&v));
            samples.push(v);
        }
        samples.sort_unstable();
        let median = samples[1000];
        // 对数正态中位数 ≈ base，允许 ±40% 抽样误差。
        assert!((78..=182).contains(&median), "median={median}");
        // 长尾存在：应有 >250ms 的样本，但极少 >1000ms。
        assert!(samples.iter().any(|&v| v > 250));
        assert!(samples.iter().filter(|&&v| v > 1000).count() < 20);
    }

    #[test]
    fn sample_range_clamps() {
        let mut p = HumanPacer::with_seed(7);
        for _ in 0..500 {
            let v = p.sample_range(1000, 4000);
            assert!((1000..=4000).contains(&v));
        }
        assert_eq!(p.sample_range(500, 500), 500);
        assert_eq!(p.sample(0, 40, 4000), 0);
    }

    #[test]
    fn hesitation_probability_is_about_two_percent() {
        let mut p = HumanPacer::with_seed(99);
        let hits = (0..5000).filter(|_| p.roll_hesitation()).count();
        assert!((50..=200).contains(&hits), "hits={hits}");
        let mut p2 = HumanPacer::with_seed(5);
        let h = p2.hesitation_ms();
        assert!((300..=900).contains(&h));
    }

    #[test]
    fn same_seed_reproduces_sequence() {
        let mut a = HumanPacer::with_seed(42);
        let mut b = HumanPacer::with_seed(42);
        for _ in 0..50 {
            assert_eq!(a.sample(200, 40, 4000), b.sample(200, 40, 4000));
        }
    }
}
