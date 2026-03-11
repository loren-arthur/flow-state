//! Newton grounding — LSP client, tree-sitter query engine, grounding engine, contradiction resolver.
//!
//! Provides code-level verification for Newton extraction pipeline facts.
//! See docs/newton/components/component-07 through component-12.
//! Fixture: temper-evolution/src/records.rs (RecordStatus at line 61).

pub mod grounding;
pub mod lsp;
pub mod resolver;
pub mod treesitter;

pub use grounding::{GroundingEngine, GroundingReport, GroundingResult};
pub use lsp::{DefinitionResult, DetectedLanguage, LspClient, LspError, ReferenceResult};
pub use resolver::{ContradictionResolver, ResolutionReport};
pub use treesitter::{
    DefinitionFallback, EndpointMatch, FieldDeclaration, QueryMatch, ReachabilityResult,
    ReferenceFallback, TreeSitterEngine, TreeSitterError,
};
