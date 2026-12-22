//! Flatten ShowPlanXML in document order without building a recursive XML DOM.
use super::{Node, Plan};
use anyhow::{Context, Result, ensure};
use dbhero_core::i18n as tr;
use quick_xml::{
    Reader, XmlVersion,
    events::{BytesStart, Event},
};
use serde_json::{Map, Value};

fn attributes(event: &BytesStart<'_>, reader: &Reader<&[u8]>) -> Result<Value> {
    let mut fields = Map::new();
    for a in event.attributes() {
        let a = a?;
        let key = std::str::from_utf8(a.key.as_ref())?;
        let text = a.decoded_and_normalized_value(XmlVersion::Implicit1_0, reader.decoder())?;
        fields.insert(key.into(), Value::String(text.into_owned()));
    }
    Ok(Value::Object(fields))
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value[key]
        .as_str()?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

pub(super) fn parse(documents: Vec<String>, sql: String) -> Result<Plan> {
    let mut nodes: Vec<Node> = vec![];
    let mut planning = None;
    let mut execution = None;
    for document in &documents {
        let mut reader = Reader::from_str(document);
        reader.config_mut().expand_empty_elements = true;
        let mut stack: Vec<usize> = vec![];
        loop {
            match reader.read_event()? {
                Event::Eof => break,
                Event::DocType(_) => anyhow::bail!(tr::ms_no_plan()),
                Event::End(e) if e.local_name().as_ref() == b"RelOp" => {
                    let i = stack.pop().context(tr::ms_no_plan())?;
                    nodes[i].end = nodes.len();
                }
                Event::Start(ref event) => {
                    let name = event.local_name();
                    match name.as_ref() {
                        b"QueryPlan" => {
                            if let Some(ms) = number(&attributes(event, &reader)?, "CompileTime") {
                                *planning.get_or_insert(0.) += ms;
                            }
                        }
                        b"QueryTimeStats" => {
                            if let Some(ms) = number(&attributes(event, &reader)?, "ElapsedTime") {
                                *execution.get_or_insert(0.) += ms;
                            }
                        }
                        b"RelOp" => {
                            let fields = attributes(event, &reader)?;
                            nodes.push(Node {
                                name: fields["PhysicalOp"].as_str().unwrap_or("RelOp").to_owned(),
                                object: String::new(),
                                depth: stack.len(),
                                end: 0,
                                estimate: number(&fields, "EstimateRows")
                                    .unwrap_or_default()
                                    .round() as u64,
                                rows: None,
                                loops: None,
                                time: None,
                                cost: number(&fields, "EstimatedTotalSubtreeCost")
                                    .unwrap_or_default(),
                                fields,
                            });
                            stack.push(nodes.len() - 1);
                        }
                        b"Object"
                        | b"RunTimeCountersPerThread"
                        | b"Warnings"
                        | b"ScalarOperator"
                            if !stack.is_empty() =>
                        {
                            let node = &mut nodes[*stack.last().unwrap()];
                            let data = attributes(event, &reader)?;
                            match name.as_ref() {
                                b"Object" => {
                                    node.object = ["Schema", "Table", "Index"]
                                        .iter()
                                        .filter_map(|k| data[*k].as_str())
                                        .collect::<Vec<_>>()
                                        .join(".");
                                    node.fields["Object"] = data;
                                }
                                b"RunTimeCountersPerThread" => {
                                    if let Some(rows) = number(&data, "ActualRows") {
                                        *node.rows.get_or_insert(0.) += rows;
                                    }
                                    if let Some(loops) = number(&data, "ActualExecutions") {
                                        node.loops = Some(
                                            node.loops.unwrap_or(0).saturating_add(loops as u64),
                                        );
                                    }
                                    // Parallel workers overlap. Do not sum elapsed times.
                                    if let Some(ms) = number(&data, "ActualElapsedms") {
                                        node.time = Some(node.time.unwrap_or(0.).max(ms));
                                    }
                                    for k in [
                                        "ActualLogicalReads",
                                        "ActualPhysicalReads",
                                        "ActualCPUms",
                                        "ActualRowsRead",
                                    ] {
                                        if let Some(v) = number(&data, k) {
                                            node.fields[k] =
                                                (node.fields[k].as_f64().unwrap_or_default() + v)
                                                    .into();
                                        }
                                    }
                                }
                                b"Warnings" => node.fields["Warnings"] = data,
                                _ if node.fields["Expression"].is_null()
                                    && data["ScalarString"].is_string() =>
                                {
                                    node.fields["Expression"] = data["ScalarString"].clone();
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        ensure!(stack.is_empty(), tr::ms_no_plan());
    }
    ensure!(!nodes.is_empty(), tr::ms_no_plan());
    let peak = nodes.iter().map(Node::metric).fold(0., f64::max);
    Ok(Plan {
        raw: documents.join("\n"),
        xml: true,
        sql,
        nodes,
        planning,
        execution,
        peak,
    })
}

#[test]
fn parallel_plan_aggregates_rows_and_preserves_sibling_ranges() {
    let xml = r#"<ShowPlanXML xmlns="http://schemas.microsoft.com/sqlserver/2004/07/showplan">
      <QueryPlan CompileTime="2"><QueryTimeStats ElapsedTime="24"/>
      <RelOp PhysicalOp="Nested Loops" EstimateRows="12" EstimatedTotalSubtreeCost="0.133">
        <RunTimeInformation>
          <RunTimeCountersPerThread ActualRows="9" ActualElapsedms="22" ActualExecutions="1"/>
          <RunTimeCountersPerThread ActualRows="11" ActualElapsedms="17" ActualExecutions="1"/>
        </RunTimeInformation>
        <RelOp PhysicalOp="Index Seek"><Object Schema="[dbo]" Table="[a&amp;b]" Index="[ix]"/></RelOp>
        <RelOp PhysicalOp="Table Scan"/>
      </RelOp></QueryPlan></ShowPlanXML>"#;
    let plan = parse(vec![xml.into()], String::new()).unwrap();
    assert_eq!(plan.nodes[0].end, 3);
    assert_eq!(plan.nodes[1].end, 2);
    assert_eq!(plan.nodes[1].object, "[dbo].[a&b].[ix]");
    assert_eq!(plan.nodes[0].time, Some(22.));
    assert_eq!(plan.nodes[0].rows, Some(20.));
    assert_eq!(plan.execution, Some(24.));
    assert!(parse(vec!["<RelOp>".into()], String::new()).is_err());
}
