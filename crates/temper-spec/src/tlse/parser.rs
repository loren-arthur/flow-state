//! TLSE XML parser.
//!
//! Parses gensim SystemSpec XML files into [`TlseSystem`].

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use thiserror::Error;

use super::types::*;

/// Errors that can occur during TLSE parsing.
#[derive(Debug, Error)]
pub enum TlseParseError {
    #[error("XML parsing error: {0}")]
    Xml(#[from] quick_xml::Error),
    #[error("Missing required element: {0}")]
    MissingElement(String),
    #[error("Missing required attribute: {0}")]
    MissingAttribute(String),
    #[error("Invalid value for {field}: {value}")]
    InvalidValue { field: String, value: String },
    #[error("UTF-8 error: {0}")]
    Utf8(#[from] std::str::Utf8Error),
}

/// Parse a TLSE system spec from XML.
pub fn parse_tlse_xml(xml: &str) -> Result<TlseSystem, TlseParseError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut system_name = String::new();
    let mut description = None;
    let mut models = Vec::new();
    let mut services = Vec::new();
    let mut behavior = None;

    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"system" => {
                    system_name = get_attr(e, "name")?;
                    // Parse system contents (data, services)
                    let (parsed_models, parsed_services) = parse_system_contents(&mut reader)?;
                    models = parsed_models;
                    services = parsed_services;
                }
                b"metadata" => {
                    let (name, desc) = parse_metadata(&mut reader)?;
                    if system_name.is_empty() {
                        system_name = name;
                    }
                    description = desc;
                }
                b"behavior" => {
                    behavior = Some(parse_behavior(&mut reader)?);
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(TlseSystem {
        name: system_name,
        description,
        models,
        services,
        behavior: behavior.unwrap_or_else(|| TlseBehavior {
            startup: None,
            baseline: TlseBaseline {
                duration: "60s".to_string(),
                traffic: vec![],
                expect: vec![],
            },
            incidents: vec![],
        }),
    })
}

fn get_attr(e: &BytesStart, name: &str) -> Result<String, TlseParseError> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == name.as_bytes() {
            return Ok(String::from_utf8_lossy(&attr.value).to_string());
        }
    }
    Err(TlseParseError::MissingAttribute(name.to_string()))
}

fn get_attr_opt(e: &BytesStart, name: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == name.as_bytes() {
            return Some(String::from_utf8_lossy(&attr.value).to_string());
        }
    }
    None
}

fn parse_system_contents(
    reader: &mut Reader<&[u8]>,
) -> Result<(Vec<DataModel>, Vec<TlseService>), TlseParseError> {
    let mut models = Vec::new();
    let mut services = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"data" => {
                    models = parse_data(reader)?;
                }
                b"service" => {
                    services.push(parse_service(e, reader)?);
                }
                _ => {}
            },
            Ok(Event::End(ref e)) if e.name().as_ref() == b"system" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok((models, services))
}

fn parse_metadata(reader: &mut Reader<&[u8]>) -> Result<(String, Option<String>), TlseParseError> {
    let mut name = String::new();
    let mut description = None;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"name" => {
                    name = reader.read_text(e.name())?.to_string();
                }
                b"description" => {
                    description = Some(reader.read_text(e.name())?.to_string());
                }
                _ => {}
            },
            Ok(Event::End(ref e)) if e.name().as_ref() == b"metadata" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok((name, description))
}

fn parse_data(reader: &mut Reader<&[u8]>) -> Result<Vec<DataModel>, TlseParseError> {
    let mut models = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) if e.name().as_ref() == b"model" => {
                models.push(parse_model(e, reader)?);
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"data" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(models)
}

fn parse_model(
    start: &BytesStart,
    reader: &mut Reader<&[u8]>,
) -> Result<DataModel, TlseParseError> {
    let name = get_attr(start, "name")?;
    let mut fields = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            // Empty field element (no children, no generator)
            Ok(Event::Empty(ref e)) if e.name().as_ref() == b"field" => {
                fields.push(DataField {
                    name: get_attr(e, "name")?,
                    field_type: get_attr(e, "type")?,
                    primary_key: get_attr_opt(e, "primary_key")
                        .map(|v| v == "true")
                        .unwrap_or(false),
                    auto_increment: get_attr_opt(e, "auto_increment")
                        .map(|v| v == "true")
                        .unwrap_or(false),
                    max_length: get_attr_opt(e, "max_length").and_then(|v| v.parse().ok()),
                    default: get_attr_opt(e, "default"),
                    generator: None,
                });
            }
            // Start field element (may have children like <generator>)
            Ok(Event::Start(ref e)) if e.name().as_ref() == b"field" => {
                let field_name = get_attr(e, "name")?;
                let field_type = get_attr(e, "type")?;
                let primary_key = get_attr_opt(e, "primary_key")
                    .map(|v| v == "true")
                    .unwrap_or(false);
                let auto_increment = get_attr_opt(e, "auto_increment")
                    .map(|v| v == "true")
                    .unwrap_or(false);
                let max_length = get_attr_opt(e, "max_length").and_then(|v| v.parse().ok());
                let default = get_attr_opt(e, "default");
                let mut generator = None;

                // Parse children until </field>
                loop {
                    match reader.read_event_into(&mut buf) {
                        Ok(Event::Start(ref inner)) if inner.name().as_ref() == b"generator" => {
                            generator = Some(
                                reader
                                    .read_text(quick_xml::name::QName(b"generator"))?
                                    .to_string(),
                            );
                        }
                        Ok(Event::End(ref inner)) if inner.name().as_ref() == b"field" => break,
                        Ok(Event::Eof) => break,
                        Err(e) => return Err(TlseParseError::Xml(e)),
                        _ => {}
                    }
                    buf.clear();
                }

                fields.push(DataField {
                    name: field_name,
                    field_type,
                    primary_key,
                    auto_increment,
                    max_length,
                    default,
                    generator,
                });
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"model" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(DataModel { name, fields })
}

fn parse_service(
    start: &BytesStart,
    reader: &mut Reader<&[u8]>,
) -> Result<TlseService, TlseParseError> {
    let name = get_attr(start, "name")?;
    let service_type = get_attr(start, "type")?;
    let mut calls = Vec::new();
    let mut tlse = None;
    let mut operations = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"calls" => {
                    let text = reader.read_text(e.name())?.to_string();
                    calls = text.split(',').map(|s| s.trim().to_string()).collect();
                }
                b"tlse" => {
                    tlse = Some(parse_tlse_metrics(reader)?);
                }
                b"operations" => {
                    operations = parse_operations(reader)?;
                }
                _ => {}
            },
            Ok(Event::End(ref e)) if e.name().as_ref() == b"service" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(TlseService {
        name,
        service_type,
        calls,
        tlse: tlse.ok_or_else(|| TlseParseError::MissingElement("tlse".to_string()))?,
        operations,
    })
}

fn parse_tlse_metrics(reader: &mut Reader<&[u8]>) -> Result<TlseMetrics, TlseParseError> {
    let mut traffic = None;
    let mut latency = None;
    let mut saturation = None;
    let mut errors = None;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(ref e)) => {
                let binding = parse_metric_binding_attrs(e)?;
                match e.name().as_ref() {
                    b"traffic" => traffic = Some(binding),
                    b"latency" => latency = Some(binding),
                    b"saturation" => saturation = Some(binding),
                    b"errors" => errors = Some(binding),
                    _ => {}
                }
            }
            Ok(Event::Start(ref e)) => {
                let tag_name = e.name().as_ref().to_vec();
                let binding = parse_metric_binding_with_children(e, reader, &tag_name)?;
                match tag_name.as_slice() {
                    b"traffic" => traffic = Some(binding),
                    b"latency" => latency = Some(binding),
                    b"saturation" => saturation = Some(binding),
                    b"errors" => errors = Some(binding),
                    _ => {}
                }
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"tlse" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(TlseMetrics {
        traffic: traffic
            .ok_or_else(|| TlseParseError::MissingElement("tlse/traffic".to_string()))?,
        latency: latency
            .ok_or_else(|| TlseParseError::MissingElement("tlse/latency".to_string()))?,
        saturation: saturation
            .ok_or_else(|| TlseParseError::MissingElement("tlse/saturation".to_string()))?,
        errors: errors
            .ok_or_else(|| TlseParseError::MissingElement("tlse/errors".to_string()))?,
    })
}

/// Parse a metric binding from an empty element (no children).
fn parse_metric_binding_attrs(e: &BytesStart) -> Result<TlseMetricBinding, TlseParseError> {
    Ok(TlseMetricBinding {
        metric: get_attr(e, "metric")?,
        unit: get_attr(e, "unit")?,
        aggregation: get_attr_opt(e, "aggregation"),
        knob: None,
    })
}

/// Parse a metric binding from a start element (may have children like <knob>).
fn parse_metric_binding_with_children(
    start: &BytesStart,
    reader: &mut Reader<&[u8]>,
    tag_name: &[u8],
) -> Result<TlseMetricBinding, TlseParseError> {
    let metric = get_attr(start, "metric")?;
    let unit = get_attr(start, "unit")?;
    let aggregation = get_attr_opt(start, "aggregation");
    let mut knob = None;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) if e.name().as_ref() == b"knob" => {
                knob = Some(TlseKnob {
                    method: get_attr(e, "method")?,
                });
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == tag_name => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(TlseMetricBinding {
        metric,
        unit,
        aggregation,
        knob,
    })
}

fn parse_operations(reader: &mut Reader<&[u8]>) -> Result<Vec<TlseOperation>, TlseParseError> {
    let mut operations = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) if e.name().as_ref() == b"operation" => {
                operations.push(parse_operation(e, reader)?);
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"operations" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(operations)
}

fn parse_operation(
    start: &BytesStart,
    reader: &mut Reader<&[u8]>,
) -> Result<TlseOperation, TlseParseError> {
    let name = get_attr(start, "name")?;
    let mut trigger = None;
    let mut trace = Vec::new();
    let mut span = None;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"trigger" => {
                    trigger = Some(parse_trigger(e, reader)?);
                }
                b"trace" => {
                    let text = reader.read_text(e.name())?.to_string();
                    trace = text
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                b"span" => {
                    span = Some(TlseSpan {
                        name: get_attr(e, "name")?,
                        span_type: get_attr(e, "type")?,
                    });
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) if e.name().as_ref() == b"span" => {
                span = Some(TlseSpan {
                    name: get_attr(e, "name")?,
                    span_type: get_attr(e, "type")?,
                });
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"operation" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(TlseOperation {
        name,
        trigger: trigger.ok_or_else(|| TlseParseError::MissingElement("trigger".to_string()))?,
        trace,
        span,
    })
}

fn parse_trigger(
    start: &BytesStart,
    reader: &mut Reader<&[u8]>,
) -> Result<TlseTrigger, TlseParseError> {
    let trigger_type = get_attr(start, "type")?;
    let mut buf = Vec::new();

    match trigger_type.as_str() {
        "external-load" => {
            let mut path = String::new();
            let mut method = String::new();
            let mut body = None;

            loop {
                match reader.read_event_into(&mut buf) {
                    Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                        if e.name().as_ref() == b"http" =>
                    {
                        path = get_attr(e, "path")?;
                        method = get_attr(e, "method")?;
                        body = get_attr_opt(e, "body");
                    }
                    Ok(Event::End(ref e)) if e.name().as_ref() == b"trigger" => break,
                    Ok(Event::Eof) => break,
                    Err(e) => return Err(TlseParseError::Xml(e)),
                    _ => {}
                }
                buf.clear();
            }

            Ok(TlseTrigger::ExternalLoad { path, method, body })
        }
        "upstream" => {
            let mut called_by = Vec::new();

            loop {
                match reader.read_event_into(&mut buf) {
                    Ok(Event::Start(ref e)) if e.name().as_ref() == b"called_by" => {
                        let text = reader.read_text(e.name())?.to_string();
                        called_by.push(text);
                    }
                    Ok(Event::End(ref e)) if e.name().as_ref() == b"trigger" => break,
                    Ok(Event::Eof) => break,
                    Err(e) => return Err(TlseParseError::Xml(e)),
                    _ => {}
                }
                buf.clear();
            }

            Ok(TlseTrigger::Upstream { called_by })
        }
        _ => Err(TlseParseError::InvalidValue {
            field: "trigger.type".to_string(),
            value: trigger_type,
        }),
    }
}

fn parse_behavior(reader: &mut Reader<&[u8]>) -> Result<TlseBehavior, TlseParseError> {
    let mut startup = None;
    let mut baseline = None;
    let mut incidents = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"startup" => {
                    startup = Some(parse_startup(reader)?);
                }
                b"baseline" => {
                    baseline = Some(parse_baseline(e, reader)?);
                }
                b"incidents" => {
                    incidents = parse_incidents(reader)?;
                }
                _ => {}
            },
            Ok(Event::End(ref e)) if e.name().as_ref() == b"behavior" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(TlseBehavior {
        startup,
        baseline: baseline.ok_or_else(|| TlseParseError::MissingElement("baseline".to_string()))?,
        incidents,
    })
}

fn parse_startup(reader: &mut Reader<&[u8]>) -> Result<TlseStartup, TlseParseError> {
    let mut seeds = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) if e.name().as_ref() == b"seed" => {
                let count_str = get_attr(e, "count")?;
                let count = count_str
                    .parse()
                    .map_err(|_| TlseParseError::InvalidValue {
                        field: "seed.count".to_string(),
                        value: count_str,
                    })?;
                seeds.push(TlseSeed {
                    operation: get_attr(e, "operation")?,
                    count,
                    data: get_attr(e, "data")?,
                });
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"startup" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(TlseStartup { seeds })
}

fn parse_baseline(
    start: &BytesStart,
    reader: &mut Reader<&[u8]>,
) -> Result<TlseBaseline, TlseParseError> {
    let duration = get_attr(start, "duration")?;
    let mut traffic = Vec::new();
    let mut expect = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"traffic" => {
                    traffic = parse_traffic_loads(reader)?;
                }
                b"expect" => {
                    expect = parse_expectations(reader)?;
                }
                _ => {}
            },
            Ok(Event::End(ref e)) if e.name().as_ref() == b"baseline" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(TlseBaseline {
        duration,
        traffic,
        expect,
    })
}

fn parse_traffic_loads(reader: &mut Reader<&[u8]>) -> Result<Vec<TlseLoad>, TlseParseError> {
    let mut loads = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) if e.name().as_ref() == b"load" => {
                let rps_str = get_attr(e, "rps")?;
                let rps = rps_str
                    .parse()
                    .map_err(|_| TlseParseError::InvalidValue {
                        field: "load.rps".to_string(),
                        value: rps_str,
                    })?;
                loads.push(TlseLoad {
                    operation: get_attr(e, "operation")?,
                    rps,
                });
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"traffic" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(loads)
}

fn parse_expectations(reader: &mut Reader<&[u8]>) -> Result<Vec<TlseExpectation>, TlseParseError> {
    let mut expectations = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if e.name().as_ref() == b"metric" =>
            {
                expectations.push(TlseExpectation {
                    metric: get_attr(e, "name")?,
                    condition: get_attr(e, "condition")?,
                });
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"expect" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(expectations)
}

fn parse_incidents(reader: &mut Reader<&[u8]>) -> Result<Vec<TlseIncident>, TlseParseError> {
    let mut incidents = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) if e.name().as_ref() == b"incident" => {
                incidents.push(parse_incident(e, reader)?);
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"incidents" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(incidents)
}

fn parse_incident(
    start: &BytesStart,
    reader: &mut Reader<&[u8]>,
) -> Result<TlseIncident, TlseParseError> {
    let name = get_attr(start, "name")?;
    let duration = get_attr(start, "duration")?;
    let mut description = None;
    let mut inject = Vec::new();
    let mut expect = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"description" => {
                    description = Some(reader.read_text(e.name())?.to_string());
                }
                b"inject" => {
                    inject = parse_injections(reader)?;
                }
                b"expect" => {
                    expect = parse_expectations(reader)?;
                }
                _ => {}
            },
            Ok(Event::End(ref e)) if e.name().as_ref() == b"incident" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(TlseIncident {
        name,
        description,
        duration,
        inject,
        expect,
    })
}

fn parse_injections(reader: &mut Reader<&[u8]>) -> Result<Vec<TlseInjection>, TlseParseError> {
    let mut injections = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"knob" => {
                    injections.push(parse_knob_injection(e, reader)?);
                }
                b"load" => {
                    let rps_str = get_attr(e, "rps")?;
                    let rps = rps_str
                        .parse()
                        .map_err(|_| TlseParseError::InvalidValue {
                            field: "load.rps".to_string(),
                            value: rps_str,
                        })?;
                    injections.push(TlseInjection::Load {
                        operation: get_attr(e, "operation")?,
                        rps,
                    });
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) if e.name().as_ref() == b"load" => {
                let rps_str = get_attr(e, "rps")?;
                let rps = rps_str
                    .parse()
                    .map_err(|_| TlseParseError::InvalidValue {
                        field: "load.rps".to_string(),
                        value: rps_str,
                    })?;
                injections.push(TlseInjection::Load {
                    operation: get_attr(e, "operation")?,
                    rps,
                });
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"inject" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(injections)
}

fn parse_knob_injection(
    start: &BytesStart,
    reader: &mut Reader<&[u8]>,
) -> Result<TlseInjection, TlseParseError> {
    let metric = get_attr(start, "metric")?;
    let method = get_attr(start, "method")?;
    let mut params = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) if e.name().as_ref() == b"param" => {
                params.push(TlseParam {
                    name: get_attr(e, "name")?,
                    value: get_attr(e, "value")?,
                });
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == b"knob" => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(TlseParseError::Xml(e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(TlseInjection::Knob {
        metric,
        method,
        params,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_minimal_api_xml() -> String {
        let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let path = std::path::Path::new(&manifest)
            .join("../../../../../gensim/experimental/v2/test-apps/minimal-api/spec.xml");
        std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("gensim fixture not found at {}", path.display()))
    }

    #[test]
    #[ignore = "requires gensim repo fixture"]
    fn test_parse_minimal_api() {
        let xml = load_minimal_api_xml();
        let system = parse_tlse_xml(&xml).expect("should parse");

        assert_eq!(system.name, "todo-app");
        assert_eq!(system.services.len(), 2);

        // Check api service
        let api = system.services.iter().find(|s| s.name == "api").unwrap();
        assert_eq!(api.service_type, "http-server");
        assert_eq!(api.calls, vec!["postgres"]);
        assert_eq!(api.operations.len(), 4);
        assert!(api.tlse.saturation.knob.is_some());
        assert_eq!(api.tlse.saturation.knob.as_ref().unwrap().method, "stress_ng");

        // Check postgres service
        let postgres = system.services.iter().find(|s| s.name == "postgres").unwrap();
        assert_eq!(postgres.service_type, "database");
        assert!(postgres.tlse.latency.knob.is_some());
        assert_eq!(postgres.tlse.latency.knob.as_ref().unwrap().method, "tc_netem");

        // Check behavior
        assert_eq!(system.behavior.baseline.duration, "60s");
        assert_eq!(system.behavior.incidents.len(), 3);

        // Check database-delay incident
        let db_delay = system.behavior.incidents.iter().find(|i| i.name == "database-delay").unwrap();
        assert_eq!(db_delay.inject.len(), 1);
        match &db_delay.inject[0] {
            TlseInjection::Knob { metric, method, params } => {
                assert_eq!(metric, "postgres.latency");
                assert_eq!(method, "tc_netem");
                assert_eq!(params.len(), 2);
            }
            _ => panic!("expected knob injection"),
        }
    }
}
