//! The arc of a session: its phases in time and the musical tension each one
//! aims at.

use serde::{Deserialize, Serialize};

/// A phase of a guided session.
///
/// Hypnosis goes through all of them; a meditation uses `Arrival`,
/// `Induction` (settling), `Work` (the practice) and `Return`. The sleep
/// variant has no `Return`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Welcome, the frame, the precautions.
    Arrival,
    /// Breath, fixation, progressive relaxation.
    Induction,
    /// Stairs, counting down, images of descent.
    Deepening,
    /// Suggestions, or the practice of a meditation.
    Work,
    /// The post-hypnotic suggestion.
    Anchor,
    /// Counting up, reorientation, energy coming back.
    Return,
}

impl Phase {
    /// The tension a phase starts and ends at, in 0..1.
    pub fn target(self) -> (f64, f64) {
        match self {
            Phase::Arrival => (0.35, 0.32),
            Phase::Induction => (0.32, 0.2),
            Phase::Deepening => (0.2, 0.1),
            Phase::Work => (0.1, 0.1),
            Phase::Anchor => (0.1, 0.12),
            Phase::Return => (0.12, 0.3),
        }
    }

    /// The order phases come in.
    pub fn rank(self) -> u8 {
        match self {
            Phase::Arrival => 0,
            Phase::Induction => 1,
            Phase::Deepening => 2,
            Phase::Work => 3,
            Phase::Anchor => 4,
            Phase::Return => 5,
        }
    }
}

/// A phase placed in time, with its tension target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Section {
    /// Which phase.
    pub phase: Phase,
    /// Start, in seconds from the beginning.
    pub start: f64,
    /// End, in seconds.
    pub end: f64,
    /// Tension aimed at the start, 0..1.
    pub tension_from: f64,
    /// Tension aimed at the end, 0..1.
    pub tension_to: f64,
}

/// The phases of a session, back to back from 0 to its end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Arc {
    /// The sections, in order, contiguous.
    pub sections: Vec<Section>,
}

/// Why an arc is not usable.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ArcError {
    /// No sections.
    #[error("an arc needs at least one section")]
    Empty,
    /// Sections overlap, leave a gap or do not start at 0.
    #[error("sections must be contiguous from 0, section {0} is not")]
    NotContiguous(usize),
    /// Phases are out of order.
    #[error("phases must come in order, section {0} does not")]
    OutOfOrder(usize),
    /// A tension outside 0..1.
    #[error("tension of section {0} is outside 0..1")]
    Tension(usize),
}

impl Arc {
    /// Places `phases` with their relative `weights` over `seconds`, each with
    /// its standard tension target.
    pub fn standard(seconds: f64, phases: &[(Phase, f64)]) -> Result<Self, ArcError> {
        let total: f64 = phases.iter().map(|(_, w)| w).sum();
        let mut start = 0.0;
        let mut sections = Vec::with_capacity(phases.len());
        for (i, (phase, weight)) in phases.iter().enumerate() {
            let end = if i + 1 == phases.len() {
                seconds
            } else {
                start + seconds * weight / total
            };
            let (tension_from, tension_to) = phase.target();
            sections.push(Section {
                phase: *phase,
                start,
                end,
                tension_from,
                tension_to,
            });
            start = end;
        }
        let arc = Self { sections };
        arc.validate()?;
        Ok(arc)
    }

    /// Checks the arc: contiguous from 0, phases in order, tensions in 0..1.
    pub fn validate(&self) -> Result<(), ArcError> {
        if self.sections.is_empty() {
            return Err(ArcError::Empty);
        }
        let mut at = 0.0;
        let mut rank = 0;
        for (i, s) in self.sections.iter().enumerate() {
            if (s.start - at).abs() > 1e-6 || s.end <= s.start {
                return Err(ArcError::NotContiguous(i));
            }
            if s.phase.rank() < rank {
                return Err(ArcError::OutOfOrder(i));
            }
            if !(0.0..=1.0).contains(&s.tension_from) || !(0.0..=1.0).contains(&s.tension_to) {
                return Err(ArcError::Tension(i));
            }
            rank = s.phase.rank();
            at = s.end;
        }
        Ok(())
    }

    /// The session's length in seconds.
    pub fn seconds(&self) -> f64 {
        self.sections.last().map_or(0.0, |s| s.end)
    }

    /// The section at `t` seconds (the last one past the end).
    pub fn section_at(&self, t: f64) -> Option<&Section> {
        self.sections
            .iter()
            .find(|s| t < s.end)
            .or(self.sections.last())
    }

    /// The tension aimed at `t` seconds, linear within a section.
    pub fn tension_at(&self, t: f64) -> f64 {
        match self.section_at(t) {
            Some(s) => {
                let x = ((t - s.start) / (s.end - s.start)).clamp(0.0, 1.0);
                s.tension_from + (s.tension_to - s.tension_from) * x
            }
            None => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hypnosis() -> Arc {
        Arc::standard(
            600.0,
            &[
                (Phase::Arrival, 0.08),
                (Phase::Induction, 0.17),
                (Phase::Deepening, 0.17),
                (Phase::Work, 0.38),
                (Phase::Anchor, 0.1),
                (Phase::Return, 0.1),
            ],
        )
        .expect("a valid arc")
    }

    #[test]
    fn standard_arcs_cover_the_whole_session() {
        let arc = hypnosis();
        assert_eq!(arc.sections.len(), 6);
        assert!((arc.seconds() - 600.0).abs() < 1e-9);
        assert_eq!(arc.section_at(599.0).map(|s| s.phase), Some(Phase::Return));
    }

    #[test]
    fn tension_falls_to_the_work_and_rises_on_return() {
        let arc = hypnosis();
        assert!(arc.tension_at(10.0) > arc.tension_at(250.0));
        assert!(arc.tension_at(599.0) > arc.tension_at(400.0));
    }

    #[test]
    fn phases_out_of_order_are_refused() {
        let err = Arc::standard(60.0, &[(Phase::Work, 1.0), (Phase::Induction, 1.0)]);
        assert_eq!(err, Err(ArcError::OutOfOrder(1)));
    }
}
