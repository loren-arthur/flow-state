//! Newton representation layer — session lifecycle, confidence scoring, delta projection.
//!
//! See docs/newton/components/component-14, component-16, component-17.

pub mod delta;
pub mod manager;
pub mod scorer;

// Re-export primary public types at crate root.
pub use delta::{
    BindingChange, DeltaDocument, DeltaPayload, DeltaProjector, EdgeChange, NodeChange,
    SpecChange,
};
pub use manager::{
    CommitResult, DesignSession, RepresentError, RepresentationManager, TemperValidationResult,
    TemperValidator,
};
pub use scorer::{
    ConfidenceReport, ConfidenceScorer, FallbackNodeEntry, GapNodeEntry, GroundingCheck,
    GroundingReport, GroundingStatus, NodeGroundingReport, PartialSpecEntry, PendingProbeEntry,
    ProbeBindingInfo, ResolutionReport, ScorerOutput, SpecGenerationResult, SpecResult,
};
