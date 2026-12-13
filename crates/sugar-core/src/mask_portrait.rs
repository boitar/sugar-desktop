//! Match the two remaining S3 mask portraits to a verified three-card board.
//! The caller owns the anchors and must discard them at a run boundary.

/// Sixteen raw RGB samples from inside the portrait, in row-major order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaskPortrait([[u8; 3]; 16]);

impl MaskPortrait {
    pub fn from_samples(rgb: [[u8; 3]; 16]) -> Option<Self> {
        // Reject flat placeholders and fades even if they happen to repeat.
        let (mut lo, mut hi) = (u16::MAX, 0);
        for [r, g, b] in rgb {
            let luma = (2 * u16::from(r) + 3 * u16::from(g) + u16::from(b)) / 6;
            lo = lo.min(luma);
            hi = hi.max(luma);
        }
        (hi >= 160 && hi - lo >= 56).then_some(Self(rgb))
    }

    fn error(&self, candidate: &Self) -> (u16, u8) {
        let mut sum = 0;
        let mut peak = 0;
        for (left, right) in self.0.iter().flatten().zip(candidate.0.iter().flatten()) {
            let delta = left.abs_diff(*right);
            sum += u16::from(delta);
            peak = peak.max(delta);
        }
        (sum, peak)
    }

    fn matches((sum, peak): (u16, u8)) -> bool {
        sum <= 4 * 16 * 3 && peak <= 14
    }

    fn unique_owner(&self, anchors: &[Self; 3]) -> Option<usize> {
        // On the reference captures the correct pair differs by <=1.38 per
        // channel on average and the nearest incorrect pair by >=32.67.
        // A single corrupted sample must not hide inside a small mean error.
        const CHANNELS: u16 = 16 * 3;
        let mut owner = None;
        for (i, anchor) in anchors.iter().enumerate() {
            let (sum, peak) = self.error(anchor);
            if Self::matches((sum, peak)) && owner.is_none() {
                owner = Some(i);
            } else if sum < 16 * CHANNELS {
                return None;
            }
        }
        owner
    }
}

/// Three-card boards are in party order. An incomplete board can supplement
/// another only if two faces are visible and every shared position agrees.
#[derive(Clone, Debug, Default)]
pub(crate) struct MaskRoster {
    round: u64,
    faces: [Option<MaskPortrait>; 3],
}

impl MaskRoster {
    pub fn enter(&mut self, round: u64) {
        if self.round != round {
            *self = Self {
                round,
                ..Default::default()
            };
        }
    }

    pub fn observe(&mut self, faces: [Option<MaskPortrait>; 3]) {
        let mut overlap = false;
        for (old, new) in self.faces.into_iter().zip(faces) {
            if let (Some(a), Some(b)) = (old, new) {
                if !MaskPortrait::matches(a.error(&b)) {
                    self.faces = if faces.iter().flatten().count() >= 2 {
                        faces
                    } else {
                        [None; 3]
                    };
                    return;
                }
                overlap = true;
            }
        }
        if faces.iter().flatten().count() < 2 {
            return;
        }
        self.faces = std::array::from_fn(|i| faces[i].or(self.faces[i].filter(|_| overlap)));
    }

    pub fn anchors(&self) -> Option<[MaskPortrait; 3]> {
        let [a, b, c] = self.faces;
        Some([a?, b?, c?])
    }
}

/// Returns party positions (top, middle, bottom = 0, 1, 2) in visible order.
/// Both matches must be independently unique. Never infer a partner by elimination.
pub fn aligned_pair(anchors: &[MaskPortrait; 3], pair: &[MaskPortrait; 2]) -> Option<[usize; 2]> {
    let left = pair[0].unique_owner(anchors)?;
    let right = pair[1].unique_owner(anchors)?;
    (left < right).then_some([left, right])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn portrait(stripe: usize) -> MaskPortrait {
        MaskPortrait::from_samples(std::array::from_fn(|i| {
            [if i % 3 == stripe { 238 } else { 30 }; 3]
        }))
        .unwrap()
    }

    #[test]
    fn roster_needs_agreeing_positions_and_never_carries_faces_across_runs_or_swaps() {
        let [a, b, c] = [portrait(0), portrait(1), portrait(2)].map(Some);
        let mut roster = MaskRoster::default();
        roster.enter(1);
        roster.observe([a, None, c]);
        roster.observe([None, b, None]);
        assert!(roster.anchors().is_none());
        roster.observe([a, b, None]);
        assert_eq!(roster.anchors().unwrap().map(Some), [a, b, c]);
        roster.observe([b, a, None]);
        assert!(roster.anchors().is_none());
        roster.observe([b, a, c]);
        assert_eq!(roster.anchors().unwrap().map(Some), [b, a, c]);
        roster.enter(2);
        roster.observe([None, a, c]);
        assert!(roster.anchors().is_none());
    }

    #[test]
    fn either_neighbour_or_the_middle_actor_can_be_missing() {
        let refs = [portrait(0), portrait(1), portrait(2)];
        for [l, r] in [[0, 1], [0, 2], [1, 2]] {
            let mut left = refs[l];
            left.0[4][2] += 7;
            assert_eq!(aligned_pair(&refs, &[left, refs[r]]), Some([l, r]));
            assert_eq!(aligned_pair(&refs, &[refs[r], left]), None);
        }
    }

    #[test]
    fn rejects_ambiguous_flat_dark_obscured_and_duplicated_portraits() {
        let [a, b, c] = [portrait(0), portrait(1), portrait(2)];
        assert_eq!(MaskPortrait::from_samples([[220; 3]; 16]), None);
        assert_eq!(
            MaskPortrait::from_samples(a.0.map(|p| p.map(|v| v / 2))),
            None
        );
        let similar = MaskPortrait(b.0.map(|p| p.map(|v| v + 8)));
        assert_eq!(aligned_pair(&[a, b, similar], &[a, b]), None);
        assert_eq!(aligned_pair(&[a, b, b], &[a, b]), None);
        assert_eq!(aligned_pair(&[a, b, c], &[a, a]), None);
        let mut covered = b;
        covered.0[7][1] = 120;
        assert_eq!(aligned_pair(&[a, b, c], &[a, covered]), None);
        assert_eq!(aligned_pair(&[a, b, c], &[a, similar]), None);
    }
}
