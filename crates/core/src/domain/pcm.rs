//! Stereo audio as floating-point samples.

/// The sample rate of every session.
pub const SESSION_RATE: u32 = 48_000;

/// Two channels of `f32` samples in −1..1, of equal length.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stereo {
    /// Samples per second.
    pub rate: u32,
    /// The left channel.
    pub left: Vec<f32>,
    /// The right channel.
    pub right: Vec<f32>,
}

impl Stereo {
    /// `frames` frames of silence.
    pub fn silence(rate: u32, frames: usize) -> Self {
        Self {
            rate,
            left: vec![0.0; frames],
            right: vec![0.0; frames],
        }
    }

    /// The same mono signal on both channels.
    pub fn from_mono(rate: u32, samples: &[f32]) -> Self {
        Self {
            rate,
            left: samples.to_vec(),
            right: samples.to_vec(),
        }
    }

    /// Frames per channel.
    pub fn frames(&self) -> usize {
        self.left.len().min(self.right.len())
    }

    /// Length in seconds.
    pub fn seconds(&self) -> f64 {
        if self.rate == 0 {
            return 0.0;
        }
        self.frames() as f64 / f64::from(self.rate)
    }

    /// The average of both channels.
    pub fn mid(&self) -> Vec<f32> {
        self.left
            .iter()
            .zip(&self.right)
            .map(|(l, r)| 0.5 * (l + r))
            .collect()
    }

    /// Interleaved samples (L, R, L, R…), as encoders want them.
    pub fn interleaved(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.frames() * 2);
        for (l, r) in self.left.iter().zip(&self.right) {
            out.push(*l);
            out.push(*r);
        }
        out
    }

    /// Splits interleaved samples back into two channels.
    pub fn from_interleaved(rate: u32, samples: &[f32]) -> Self {
        let mut left = Vec::with_capacity(samples.len() / 2);
        let mut right = Vec::with_capacity(samples.len() / 2);
        for [l, r] in samples.as_chunks::<2>().0 {
            left.push(*l);
            right.push(*r);
        }
        Self { rate, left, right }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaving_round_trips() {
        let s = Stereo {
            rate: 48_000,
            left: vec![0.1, 0.2],
            right: vec![-0.1, -0.2],
        };
        assert_eq!(s.interleaved(), vec![0.1, -0.1, 0.2, -0.2]);
        assert_eq!(Stereo::from_interleaved(48_000, &s.interleaved()), s);
        assert!((s.seconds() - 2.0 / 48_000.0).abs() < 1e-12);
    }
}
