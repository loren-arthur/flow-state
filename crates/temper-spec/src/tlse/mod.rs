//! TLSE (Traffic-Latency-Saturation-Errors) specification parser and converter.
//!
//! Parses gensim SystemSpec XML files and converts them to I/O Automaton specs
//! that can be verified by Temper's verification cascade.
//!
//! # Architecture
//!
//! ```text
//! SystemSpec XML (gensim format)
//!       ↓ parse_tlse_xml()
//! TlseSystem (services, operations, behavior)
//!       ↓ tlse_to_ioa()
//! Vec<Automaton> (one per service)
//!       ↓ to_state_machine() (existing)
//! StateMachine (for verification)
//! ```
//!
//! # CIRCA Physics Model
//!
//! TLSE captures four service health dimensions with causal relationships:
//!
//! - **Traffic (T)**: Request rate → drives saturation
//! - **Latency (L)**: Response time → affected by saturation
//! - **Saturation (S)**: Resource utilization → causes latency/errors
//! - **Errors (E)**: Failure rate → caused by high saturation
//!
//! These relationships are encoded as guards and invariants in the generated IOA specs.

mod converter;
mod parser;
mod types;

pub use converter::{automaton_to_toml, tlse_to_ioa, TlseConversionError};
pub use parser::{parse_tlse_xml, TlseParseError};
pub use types::*;
