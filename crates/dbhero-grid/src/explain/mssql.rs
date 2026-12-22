//! Flatten ShowPlanXML in document order without building a recursive XML DOM.
use super::{Node, Plan, graph};
use anyhow::{Context, Result, ensure};
use dbhero_core::i18n as tr;
use quick_xml::{
    Reader, XmlVersion,
    events::{BytesStart, Event},
};
use serde_json::{Map, Value};

/// SSMS saves .sqlplan files as either UTF-8 or UTF-16. Decode before
/// tokenizing so the XML reader always sees a UTF-8 stream.
pub fn parse_file(bytes: Vec<u8>) -> Result<Plan> {
    let xml = match bytes.as_slice() {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes)?,
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes)?,
        [b'<', 0, ..] => utf16(&bytes, u16::from_le_bytes)?,
        [0, b'<', ..] => utf16(&bytes, u16::from_be_bytes)?,
        _ => String::from_utf8(bytes).context(tr::ms_plan_invalid())?,
    };
    parse(vec![xml], String::new()).context(tr::ms_plan_invalid())
}

fn utf16(bytes: &[u8], decode: fn([u8; 2]) -> u16) -> Result<String> {
    let (units, tail) = bytes.as_chunks::<2>();
    ensure!(tail.is_empty(), tr::ms_plan_invalid());
    char::decode_utf16(units.iter().copied().map(decode))
        .collect::<Result<String, _>>()
        .context(tr::ms_plan_invalid())
}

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

pub fn parse(mut documents: Vec<String>, mut sql: String) -> Result<Plan> {
    let mut nodes: Vec<Node> = vec![];
    let mut planning = None;
    let mut execution = None;
    for document in &documents {
        let mut reader = Reader::from_str(document.trim_start_matches('\u{feff}'));
        reader.config_mut().expand_empty_elements = true;
        let mut stack: Vec<usize> = vec![];
        let mut depth = 0usize;
        let mut saw_root = false;
        let mut warnings: Option<(usize, Value)> = None;
        let mut queries: Vec<(usize, Value)> = Vec::new();
        let mut statements = Vec::new();
        loop {
            match reader.read_event()? {
                Event::Eof => break,
                Event::DocType(_) => anyhow::bail!(tr::ms_no_plan()),
                Event::Text(text) if depth == 0 => {
                    ensure!(text.iter().all(u8::is_ascii_whitespace), tr::ms_no_plan());
                }
                Event::CData(_) | Event::GeneralRef(_) if depth == 0 => {
                    anyhow::bail!(tr::ms_no_plan())
                }
                Event::End(e) => {
                    if warnings.as_ref().is_some_and(|(level, _)| *level == depth)
                        && let Some((_, data)) = warnings.take()
                    {
                        if let Some(&i) = stack.last() {
                            nodes[i].fields["Warnings"] = data;
                        } else if let Some((_, query_warnings)) = queries.last_mut() {
                            *query_warnings = data;
                        }
                    }
                    if e.local_name().as_ref() == b"QueryPlan"
                        && let Some((root, data)) = queries.pop()
                        && !data.is_null()
                        && let Some(node) = nodes.get_mut(root)
                    {
                        node.fields["QueryWarnings"] = data;
                    }
                    if e.local_name().as_ref() == b"RelOp" {
                        let i = stack.pop().context(tr::ms_no_plan())?;
                        nodes[i].end = nodes.len();
                    }
                    if statements.last().is_some_and(|(level, _)| *level == depth) {
                        statements.pop();
                    }
                    depth = depth.checked_sub(1).context(tr::ms_no_plan())?;
                }
                Event::Start(ref event) => {
                    let name = event.local_name();
                    if depth == 0 {
                        ensure!(
                            !saw_root && name.as_ref() == b"ShowPlanXML",
                            tr::ms_no_plan()
                        );
                        saw_root = true;
                    }
                    depth += 1;
                    if let Some((_, warnings)) = &mut warnings {
                        // SpillToTempDb, PlanAffectingConvert, etc. are child
                        // elements, sometimes repeated, not attributes of Warnings.
                        let key = std::str::from_utf8(name.as_ref())?;
                        let data = attributes(event, &reader)?;
                        let entry = &mut warnings[key];
                        if !entry.is_array() {
                            *entry = Value::Array(Vec::new());
                        }
                        entry.as_array_mut().unwrap().push(data);
                        continue;
                    }
                    match name.as_ref() {
                        key if key.starts_with(b"Stmt") => {
                            let mut fields = attributes(event, &reader)?;
                            statements.push((depth, fields["StatementText"].take()));
                        }
                        b"QueryPlan" => {
                            // Query-level warnings can precede the first RelOp.
                            queries.push((nodes.len(), Value::Null));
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
                            let mut fields = attributes(event, &reader)?;
                            if stack.is_empty()
                                && let Some((_, text)) = statements.last_mut()
                                && let Some(value) = text.as_str()
                            {
                                if sql.is_empty() {
                                    sql = value.to_owned();
                                }
                                fields["StatementText"] = text.take();
                            }
                            nodes.push(Node {
                                name: fields["PhysicalOp"].as_str().unwrap_or("RelOp").to_owned(),
                                object: String::new(),
                                depth: stack.len(),
                                end: 0,
                                estimate: number(&fields, "EstimateRows"),
                                rows: None,
                                loops: None,
                                time: None,
                                cost: number(&fields, "EstimatedTotalSubtreeCost")
                                    .unwrap_or_default(),
                                fields,
                            });
                            stack.push(nodes.len() - 1);
                        }
                        b"Warnings" => warnings = Some((depth, attributes(event, &reader)?)),
                        b"Object" | b"RunTimeCountersPerThread" | b"ScalarOperator"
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
        ensure!(saw_root && depth == 0 && stack.is_empty(), tr::ms_no_plan());
    }
    ensure!(!nodes.is_empty(), tr::ms_no_plan());
    let peak = Node::peak(&nodes);
    Ok(Plan {
        raw: if documents.len() == 1 {
            documents.pop().unwrap()
        } else {
            documents.join("\n")
        },
        graph: Some(graph::Layout::new(&nodes)),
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

#[test]
fn sqlplan_decodes_unicode_and_preserves_statements_and_warnings() {
    let xml = r#"<?xml version="1.0" encoding="utf-16"?>
    <sp:ShowPlanXML xmlns:sp="http://schemas.microsoft.com/sqlserver/2004/07/showplan">
      <sp:StmtSimple StatementText="SELECT N'товар &amp; цена'">
        <sp:QueryPlan>
          <sp:Warnings><sp:PlanAffectingConvert Expression="query"/></sp:Warnings>
          <sp:RelOp PhysicalOp="Sort" EstimateRows="1.25">
          <sp:Warnings NoJoinPredicate="true">
            <sp:SpillToTempDb SpillLevel="2"/>
            <sp:PlanAffectingConvert Expression="a"/>
            <sp:PlanAffectingConvert Expression="b"/>
          </sp:Warnings>
          <sp:RunTimeCountersPerThread ActualRows="0" ActualElapsedms="3"/>
          <sp:RelOp PhysicalOp="Index Scan" EstimatedTotalSubtreeCost="99"/>
        </sp:RelOp></sp:QueryPlan>
      </sp:StmtSimple>
      <sp:StmtSimple StatementText="SELECT 2"><sp:RelOp PhysicalOp="Constant Scan"/></sp:StmtSimple>
    </sp:ShowPlanXML>"#;
    for little in [true, false] {
        let bytes = std::iter::once(0xfeff)
            .chain(xml.encode_utf16())
            .flat_map(|u| {
                if little {
                    u.to_le_bytes()
                } else {
                    u.to_be_bytes()
                }
            })
            .collect();
        let plan = parse_file(bytes).unwrap();
        assert_eq!(plan.sql, "SELECT N'товар & цена'");
        assert_eq!(plan.nodes[0].estimate_text(), "1.25");
        assert_eq!(plan.nodes[0].rows, Some(0.));
        assert_eq!(plan.nodes[0].end, 2);
        assert_eq!(plan.nodes[1].metric(true), None);
        assert_eq!(plan.peak, 3.);
        assert_eq!(plan.nodes[2].fields["StatementText"], "SELECT 2");
        let warnings = &plan.nodes[0].fields["Warnings"];
        assert_eq!(
            plan.nodes[0].fields["QueryWarnings"]["PlanAffectingConvert"][0]["Expression"],
            "query"
        );
        assert!(plan.nodes[0].warned());
        assert!(!plan.nodes[2].warned());
        assert_eq!(warnings["NoJoinPredicate"], "true");
        assert_eq!(warnings["SpillToTempDb"][0]["SpillLevel"], "2");
        assert_eq!(warnings["PlanAffectingConvert"][1]["Expression"], "b");
    }
}

#[test]
fn rejects_non_plans_truncation_and_document_types() {
    for xml in [
        "<ShowPlanXML/>",
        "<other><RelOp/></other>",
        "<ShowPlanXML><RelOp/>",
        "<ShowPlanXML><RelOp/></ShowPlanXML><ShowPlanXML/>",
        "text<ShowPlanXML><RelOp/></ShowPlanXML>",
        "<!DOCTYPE ShowPlanXML><ShowPlanXML><RelOp/></ShowPlanXML>",
    ] {
        assert!(parse_file(xml.as_bytes().to_vec()).is_err(), "{xml}");
    }
    assert!(parse_file(vec![0xff, 0xfe, 0]).is_err());
}
