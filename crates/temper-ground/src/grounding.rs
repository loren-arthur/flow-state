//! Grounding engine — verifies extracted facts against source code.
//!
//! Coordinates LSP and tree-sitter queries to confirm, partially confirm,
//! or contradict assertions made by extraction agents.
//! Skeleton: will be fleshed out once temper-graph is available.
//! See Component 11 design doc.

/// Outcome of grounding a single extracted fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GroundingResult {
    /// The fact was confirmed by source code evidence.
    Confirmed,
    /// The fact was partially confirmed (some evidence found, some missing).
    PartiallyConfirmed,
    /// The fact was contradicted by source code evidence.
    Contradicted,
}

/// Engine that orchestrates grounding checks against source code.
///
/// Uses LSP and tree-sitter to verify facts from extraction agents.
pub struct GroundingEngine;

/// Report summarizing grounding results for a set of facts.
pub struct GroundingReport;
