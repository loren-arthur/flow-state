//! TLSE specification types.
//!
//! These types represent a gensim SystemSpec XML file after parsing.

use serde::{Deserialize, Serialize};

/// A complete TLSE system specification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseSystem {
    /// System name.
    pub name: String,
    /// System description.
    pub description: Option<String>,
    /// Data models.
    pub models: Vec<DataModel>,
    /// Services in the system.
    pub services: Vec<TlseService>,
    /// Behavior specification.
    pub behavior: TlseBehavior,
}

/// A data model definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataModel {
    /// Model name (e.g., "item").
    pub name: String,
    /// Fields in the model.
    pub fields: Vec<DataField>,
}

/// A field in a data model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataField {
    /// Field name.
    pub name: String,
    /// Field type (integer, string, timestamp, etc.).
    pub field_type: String,
    /// Whether this is a primary key.
    pub primary_key: bool,
    /// Whether this field auto-increments.
    pub auto_increment: bool,
    /// Maximum length for string fields.
    pub max_length: Option<u32>,
    /// Default value expression.
    pub default: Option<String>,
    /// Generator expression for synthetic data.
    pub generator: Option<String>,
}

/// A service in the TLSE system.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseService {
    /// Service name (e.g., "api", "postgres").
    pub name: String,
    /// Service type (e.g., "http-server", "database").
    pub service_type: String,
    /// Services this service calls.
    pub calls: Vec<String>,
    /// TLSE metric configuration.
    pub tlse: TlseMetrics,
    /// Operations this service exposes.
    pub operations: Vec<TlseOperation>,
}

/// TLSE metric configuration for a service.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseMetrics {
    /// Traffic metric binding.
    pub traffic: TlseMetricBinding,
    /// Latency metric binding.
    pub latency: TlseMetricBinding,
    /// Saturation metric binding.
    pub saturation: TlseMetricBinding,
    /// Errors metric binding.
    pub errors: TlseMetricBinding,
}

/// A single TLSE metric binding.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseMetricBinding {
    /// Metric name in the observability system.
    pub metric: String,
    /// Unit (e.g., "req/s", "ms", "percent").
    pub unit: String,
    /// Aggregation method (e.g., "p95").
    pub aggregation: Option<String>,
    /// Knob for fault injection on this metric.
    pub knob: Option<TlseKnob>,
}

/// A fault injection knob.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseKnob {
    /// Injection method (e.g., "tc_netem", "stress_ng", "connection_leak").
    pub method: String,
}

/// An operation exposed by a service.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseOperation {
    /// Operation name (e.g., "list_items").
    pub name: String,
    /// How this operation is triggered.
    pub trigger: TlseTrigger,
    /// Trace spans this operation produces.
    pub trace: Vec<String>,
    /// Span metadata for database operations.
    pub span: Option<TlseSpan>,
}

/// How an operation is triggered.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TlseTrigger {
    /// Triggered by external load (HTTP requests).
    ExternalLoad {
        /// HTTP path.
        path: String,
        /// HTTP method.
        method: String,
        /// Request body model name.
        body: Option<String>,
    },
    /// Triggered by upstream service calls.
    Upstream {
        /// Operations that call this one.
        called_by: Vec<String>,
    },
}

/// Span metadata for database operations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseSpan {
    /// Span name.
    pub name: String,
    /// Span type (e.g., "SELECT", "INSERT").
    pub span_type: String,
}

/// Behavior specification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseBehavior {
    /// Startup configuration.
    pub startup: Option<TlseStartup>,
    /// Baseline behavior.
    pub baseline: TlseBaseline,
    /// Incident scenarios.
    pub incidents: Vec<TlseIncident>,
}

/// Startup configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseStartup {
    /// Seed operations to run at startup.
    pub seeds: Vec<TlseSeed>,
}

/// A seed operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseSeed {
    /// Operation to call (e.g., "api.create_item").
    pub operation: String,
    /// Number of times to call.
    pub count: u32,
    /// Data generation strategy.
    pub data: String,
}

/// Baseline behavior.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseBaseline {
    /// Duration of baseline phase.
    pub duration: String,
    /// Traffic load during baseline.
    pub traffic: Vec<TlseLoad>,
    /// Expected metric conditions.
    pub expect: Vec<TlseExpectation>,
}

/// A traffic load specification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseLoad {
    /// Operation to load (e.g., "api.list_items").
    pub operation: String,
    /// Requests per second.
    pub rps: u32,
}

/// An expected metric condition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseExpectation {
    /// Metric name (e.g., "api.latency").
    pub metric: String,
    /// Condition (e.g., "< 100ms", "> 5%").
    pub condition: String,
}

/// An incident scenario.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseIncident {
    /// Incident name.
    pub name: String,
    /// Incident description.
    pub description: Option<String>,
    /// Duration of the incident.
    pub duration: String,
    /// Injections to apply.
    pub inject: Vec<TlseInjection>,
    /// Expected conditions during incident.
    pub expect: Vec<TlseExpectation>,
}

/// An injection during an incident.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TlseInjection {
    /// Inject via a knob (fault injection).
    Knob {
        /// Metric to inject on (e.g., "postgres.latency").
        metric: String,
        /// Method to use (e.g., "tc_netem").
        method: String,
        /// Parameters for the injection.
        params: Vec<TlseParam>,
    },
    /// Inject via load change.
    Load {
        /// Operation to load.
        operation: String,
        /// New RPS value.
        rps: u32,
    },
}

/// A parameter for an injection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlseParam {
    /// Parameter name.
    pub name: String,
    /// Parameter value.
    pub value: String,
}

/// CIRCA physics configuration (constants).
#[derive(Debug, Clone)]
pub struct CircaPhysics {
    /// Saturation threshold for degraded status (0.0-1.0).
    pub saturation_degraded_threshold: f64,
    /// Saturation threshold for overloaded status (0.0-1.0).
    pub saturation_overloaded_threshold: f64,
    /// Latency multiplier when saturated.
    pub latency_saturation_multiplier: f64,
    /// Error rate threshold for down status (0.0-1.0).
    pub error_down_threshold: f64,
}

impl Default for CircaPhysics {
    fn default() -> Self {
        Self {
            saturation_degraded_threshold: 0.70,
            saturation_overloaded_threshold: 0.95,
            latency_saturation_multiplier: 10.0,
            error_down_threshold: 0.50,
        }
    }
}
