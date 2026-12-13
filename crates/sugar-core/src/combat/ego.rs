use crate::LogicalPoint;

/// Left-hand battle skill rail. Missing readings include animated or occluded HUDs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EgoEvidence {
    /// Whole EP available; the partially filled next segment is not spendable.
    pub ep: Option<u8>,
    /// Screen order, top to bottom.
    pub slots: [EgoSlot; 3],
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EgoSlot {
    pub ready: Option<bool>,
    pub cost: Option<u8>,
    /// Present only for a verified affordable, enabled button.
    pub point: Option<LogicalPoint>,
}
