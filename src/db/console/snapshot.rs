//! Console commands can have side effects, including SELECTs which advance a
//! sequence. Retain the output instead of re-running SQL for paging or export.
use super::*;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

const STRIDE: usize = 128;
type Row = Arc<Vec<Cell>>;

#[derive(Debug)]
enum Rows {
    Page(Vec<Row>),
    File {
        file: Mutex<File>,
        offsets: Vec<u64>,
    },
}

#[derive(Debug)]
pub(crate) struct Snapshot {
    names: Vec<String>,
    temporal: Vec<Option<Temporal>>,
    rows: Rows,
    len: usize,
    namespace: Namespace,
}

impl Snapshot {
    pub(in crate::db) fn scan(
        &self,
        read: &Read,
        preview: bool,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<Namespace> {
        self.namespace.check(read)?;
        sink.columns(self.names.clone())?;
        sink.temporal_columns(self.temporal.clone());
        let start = if preview { read.offset } else { 0 };
        let end = if preview {
            self.len.min(read.end()?)
        } else {
            self.len
        };
        if start < end {
            match &self.rows {
                Rows::Page(rows) => {
                    for row in &rows[start..end] {
                        cancel.check()?;
                        sink.row(row.as_ref().clone())?;
                    }
                }
                Rows::File { file, offsets } => {
                    let block = start / STRIDE;
                    let mut file = file
                        .lock()
                        .map_err(|_| anyhow::anyhow!(tr::invalid_page()))?;
                    file.seek(SeekFrom::Start(offsets[block]))?;
                    let mut reader = BufReader::new(&mut *file);
                    let mut buf = vec![];
                    for i in block * STRIDE..end {
                        cancel.check()?;
                        buf.clear();
                        ensure!(reader.read_until(b'\n', &mut buf)? > 0, tr::invalid_page());
                        if i >= start {
                            sink.row(serde_json::from_slice(&buf)?)?;
                        }
                    }
                }
            }
        }
        Ok(self.namespace.clone())
    }
}

struct Spill {
    writer: BufWriter<File>,
    offsets: Vec<u64>,
}

impl Spill {
    fn push(&mut self, n: usize, row: &[Cell]) -> Result<()> {
        if n.is_multiple_of(STRIDE) {
            self.offsets.push(self.writer.stream_position()?);
        }
        serde_json::to_writer(&mut self.writer, row)?;
        self.writer.write_all(b"\n")?;
        Ok(())
    }
}

struct Capture {
    grid: Grid,
    len: usize,
    spill: Option<Spill>,
}
impl Capture {
    fn push(&mut self, row: Vec<Cell>) -> Result<()> {
        if self.len < self.grid.limit {
            self.grid.rows.push(Arc::new(row));
        } else {
            if self.spill.is_none() {
                let mut spill = Spill {
                    // An unnamed file is removed by the OS on last close, even on a crash.
                    writer: BufWriter::with_capacity(64 * 1024, tempfile::tempfile()?),
                    offsets: vec![],
                };
                for (i, row) in self.grid.rows.iter().enumerate() {
                    spill.push(i, row)?;
                }
                self.spill = Some(spill);
            }
            self.spill.as_mut().unwrap().push(self.len, &row)?;
            self.grid.truncated = true;
        }
        self.len += 1;
        Ok(())
    }
    fn finish(mut self, ns: &Namespace) -> Result<Grid> {
        let rows = match self.spill {
            Some(mut spill) => {
                spill.writer.flush()?;
                Rows::File {
                    file: Mutex::new(spill.writer.into_inner().map_err(|e| e.into_error())?),
                    offsets: spill.offsets,
                }
            }
            None => Rows::Page(self.grid.rows.clone()),
        };
        let snapshot = Snapshot {
            names: self.grid.columns.clone(),
            temporal: self.grid.temporal.clone(),
            rows,
            len: self.len,
            namespace: ns.clone(),
        };
        self.grid.request = Read {
            expected: Some(ns.clone()),
            limit: self.grid.limit,
            snapshot: Some(Arc::new(snapshot)),
            ..Default::default()
        };
        Ok(self.grid)
    }
}

pub(in crate::db) struct Results {
    pub namespace: Namespace,
    pub(super) pages: Option<FirstPages>,
    limit: usize,
    sets: VecDeque<Grid>,
    current: Option<Capture>,
    affected: Option<u64>,
}

impl Results {
    pub(in crate::db) fn new(limit: usize, namespace: Namespace) -> Self {
        Self {
            namespace,
            pages: None,
            limit,
            sets: VecDeque::new(),
            current: None,
            affected: None,
        }
    }

    fn finish_set(&mut self) -> Result<()> {
        if let Some(set) = self.current.take() {
            retain_result(&mut self.sets, set.finish(&self.namespace)?);
        }
        Ok(())
    }

    pub(in crate::db) fn finish(mut self) -> Result<Vec<Grid>> {
        if self.current.is_none() && self.sets.is_empty() {
            let (name, value) = match self.affected {
                Some(n) => (
                    tr::console_affected(),
                    Cell::new(n.to_string(), Kind::Number),
                ),
                None => (
                    tr::console_status(),
                    Cell::new(tr::console_ok(), Kind::Text),
                ),
            };
            self.columns(vec![name.into()])?;
            self.row(vec![value])?;
        }
        self.finish_set()?;
        Ok(self.sets.into())
    }
}
impl RowSink for Results {
    fn affected(&mut self, n: u64) {
        self.affected = Some(self.affected.unwrap_or(0).saturating_add(n));
    }

    fn columns(&mut self, names: Vec<String>) -> Result<()> {
        self.finish_set()?;
        self.current = Some(Capture {
            grid: Grid {
                result_index: self.sets.back().map_or(0, |g| g.result_index + 1),
                columns: names,
                limit: self.limit,
                ..Grid::default()
            },
            len: 0,
            spill: None,
        });
        Ok(())
    }
    fn temporal_columns(&mut self, types: Vec<Option<Temporal>>) {
        if let Some(c) = &mut self.current {
            c.grid.temporal = types;
        }
    }
    fn row(&mut self, row: Vec<Cell>) -> Result<()> {
        let capture = self.current.as_mut().context(tr::invalid_page())?;
        capture.push(row)?;
        if capture.len == self.limit
            && let Some(pages) = &self.pages
            && pages.base + capture.grid.result_index < RESULT_LIMIT
        {
            // Share the row Arcs. Only the final snapshot is pageable/exportable.
            let mut page = capture.grid.clone();
            page.request.limit = self.limit;
            page.request.expected = Some(self.namespace.clone());
            let _ = pages.sender.send((pages.base + page.result_index, page));
        }
        Ok(())
    }
}
