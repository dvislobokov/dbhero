use anyhow::{Context, Result, ensure};
use dbhero_core::i18n as tr;
use dbhero_engine::{Grid, RowSink, SharedRow, Source};
use dbhero_sql::catalog::{Cell, Kind};
use rust_xlsxwriter::{Format as Style, Workbook};
use std::{
    borrow::Cow,
    collections::HashSet,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    Json,
    #[default]
    Csv,
    Xlsx,
}
impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Xlsx => "xlsx",
        }
    }
}

pub enum Rows {
    Visible(Arc<Grid>, Vec<usize>, Vec<usize>),
    All(Source, Box<dbhero_engine::Read>),
}

impl Rows {
    pub fn all(source: Source, read: dbhero_engine::Read) -> Self {
        Self::All(source, Box::new(read))
    }
}

#[derive(Default)]
pub struct Progress {
    pub written: AtomicUsize,
    pub cancelled: AtomicBool,
    pub stop: dbhero_engine::Cancel,
}
impl Progress {
    fn check(&self) -> Result<()> {
        ensure!(!self.cancelled.load(Relaxed), tr::export_cancelled());
        Ok(())
    }
}

pub fn save(path: &Path, format: Format, rows: Rows, progress: &Progress) -> Result<usize> {
    let mut path = path.to_owned();
    let append_ext = path.extension().is_none();
    if append_ext {
        path.set_extension(format.extension());
    }
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(format.extension())),
        tr::extension(format.extension())
    );
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context(tr::choose_folder())?)?;
    let mut output = Output::new(temp.as_file_mut(), format, progress)?;
    progress.check()?;
    match rows {
        Rows::Visible(grid, indices, columns) => {
            output.columns(columns.iter().map(|&j| grid.columns[j].clone()).collect())?;
            for i in indices {
                output.write_row(columns.iter().map(|&j| &grid.rows[i][j]))?;
            }
        }
        Rows::All(source, read) => {
            source.scan(&read, false, &progress.stop, &mut output)?;
        }
    }
    progress.check()?;
    output.finish()?;
    temp.as_file_mut().sync_all()?;
    progress.check()?;
    // The native save dialog can only confirm overwrites of the exact selected path.
    if append_ext {
        temp.persist_noclobber(path)?;
    } else {
        temp.persist(path)?;
    }
    Ok(progress.written.load(Relaxed))
}

enum Writer<'a> {
    Json(BufWriter<&'a mut File>),
    Csv(Box<csv::Writer<&'a mut File>>),
    Excel(Box<Workbook>, &'a mut File),
}

struct Output<'a> {
    writer: Writer<'a>,
    progress: &'a Progress,
    columns: Vec<String>,
}

fn csv_text(value: &str) -> Cow<'_, str> {
    if value.trim_start().starts_with(['=', '+', '-', '@']) || value.starts_with(['\t', '\r', '\n'])
    {
        Cow::Owned(format!("'{value}"))
    } else {
        Cow::Borrowed(value)
    }
}

impl<'a> Output<'a> {
    fn new(file: &'a mut File, format: Format, progress: &'a Progress) -> Result<Self> {
        let writer = match format {
            Format::Json => {
                let mut out = BufWriter::new(file);
                out.write_all(b"[")?;
                Writer::Json(out)
            }
            Format::Csv => {
                file.write_all(b"\xef\xbb\xbf")?;
                Writer::Csv(Box::new(
                    csv::WriterBuilder::new()
                        .terminator(csv::Terminator::CRLF)
                        .from_writer(file),
                ))
            }
            Format::Xlsx => {
                let mut book = Box::new(Workbook::new());
                book.add_worksheet_with_constant_memory()?
                    .set_name(tr::data())?
                    .set_freeze_panes(1, 0)?;
                Writer::Excel(book, file)
            }
        };
        Ok(Self {
            writer,
            progress,
            columns: Vec::new(),
        })
    }

    fn write_row<'c>(&mut self, cells: impl ExactSizeIterator<Item = &'c Cell>) -> Result<()> {
        self.progress.check()?;
        ensure!(
            cells.len() == self.columns.len(),
            tr::column_count_changed()
        );
        let index = self.progress.written.load(Relaxed);
        match &mut self.writer {
            Writer::Json(out) => {
                if index > 0 {
                    out.write_all(b",")?;
                }
                out.write_all(b"\n  {")?;
                for (j, (name, cell)) in self.columns.iter().zip(cells).enumerate() {
                    if j > 0 {
                        out.write_all(b",")?;
                    }
                    serde_json::to_writer(&mut *out, name)?;
                    out.write_all(b":")?;
                    match cell.kind {
                        Kind::Null => out.write_all(b"null")?,
                        Kind::Bool => match cell.boolean() {
                            Some(value) => serde_json::to_writer(&mut *out, &value)?,
                            None => serde_json::to_writer(&mut *out, &cell.text)?,
                        },
                        Kind::Number if cell.parse::<serde_json::Number>().is_ok() => {
                            out.write_all(cell.as_bytes())?
                        }
                        _ => serde_json::to_writer(&mut *out, &cell.text)?,
                    }
                }
                out.write_all(b"}")?;
            }
            Writer::Csv(out) => {
                for cell in cells {
                    match cell.kind {
                        Kind::Null => out.write_field("")?,
                        Kind::Text | Kind::Binary | Kind::Document => {
                            out.write_field(csv_text(cell).as_bytes())?
                        }
                        _ => out.write_field(&cell.text)?,
                    }
                }
                out.write_record(None::<&[u8]>)?;
            }
            Writer::Excel(book, _) => {
                ensure!(index < 1_048_575, tr::sheet_full());
                let sheet = book.worksheet_from_index(0)?;
                let row = (index + 1) as u32;
                for (j, cell) in cells.enumerate() {
                    let col = j as u16;
                    match cell.kind {
                        Kind::Null => sheet.write_blank(row, col, &Style::new())?,
                        Kind::Bool => match cell.boolean() {
                            Some(value) => sheet.write_boolean(row, col, value)?,
                            None => sheet.write_string(row, col, &cell.text)?,
                        },
                        Kind::Number
                            if cell.bytes().filter(u8::is_ascii_digit).count() <= 15
                                && cell.parse::<f64>().is_ok_and(f64::is_finite) =>
                        {
                            sheet.write_number(row, col, cell.parse::<f64>()?)?
                        }
                        // Write strings explicitly. Spreadsheet formulas are never executed.
                        _ => sheet.write_string(row, col, &cell.text)?,
                    };
                }
            }
        }
        self.progress.written.store(index + 1, Relaxed);
        Ok(())
    }

    fn write_full_row(&mut self, cells: &[Cell]) -> Result<()> {
        // Full JSON exports preserve heterogeneous documents. Exporting a
        // visible selection still honors the selected grid columns.
        if let Writer::Json(out) = &mut self.writer
            && let Some(cell) = cells.last().filter(|c| c.kind == Kind::Document)
        {
            self.progress.check()?;
            if self.progress.written.load(Relaxed) > 0 {
                out.write_all(b",")?;
            }
            out.write_all(b"\n  ")?;
            out.write_all(cell.as_bytes())?;
            self.progress.written.fetch_add(1, Relaxed);
            return Ok(());
        }
        self.write_row(cells.iter())
    }

    fn finish(self) -> Result<()> {
        match self.writer {
            Writer::Json(mut out) => {
                out.write_all(b"\n]\n")?;
                out.flush()?;
            }
            Writer::Csv(mut out) => out.flush()?,
            Writer::Excel(mut book, file) => book.save_to_writer(file)?,
        }
        Ok(())
    }
}

impl RowSink for Output<'_> {
    fn columns(&mut self, mut names: Vec<String>) -> Result<()> {
        match &mut self.writer {
            Writer::Json(_) => {
                let mut used = HashSet::new();
                for name in &mut names {
                    let base = name.clone();
                    let mut n = 1;
                    while !used.insert(name.clone()) {
                        n += 1;
                        *name = format!("{base}_{n}");
                    }
                }
            }
            Writer::Csv(out) => {
                for name in &names {
                    out.write_field(csv_text(name).as_bytes())?;
                }
                out.write_record(None::<&[u8]>)?;
            }
            Writer::Excel(book, _) => {
                ensure!(names.len() <= 16_384, tr::too_many_columns());
                let sheet = book.worksheet_from_index(0)?;
                let style = Style::new()
                    .set_bold()
                    .set_font_color(0xFFFFFFu32)
                    .set_background_color(0x223D60u32);
                for (j, name) in names.iter().enumerate() {
                    sheet.set_column_width(
                        j as u16,
                        (name.chars().count() + 4).clamp(18, 50) as f64,
                    )?;
                    sheet.write_string_with_format(0, j as u16, name, &style)?;
                }
            }
        }
        self.columns = names;
        Ok(())
    }
    fn row(&mut self, cells: Vec<Cell>) -> Result<()> {
        self.write_full_row(&cells)
    }
    fn shared_row(&mut self, row: SharedRow) -> Result<()> {
        self.write_full_row(&row)
    }
}

#[cfg(test)]
mod live;
#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Read};

    fn many() -> Rows {
        Rows::all(
            Source::demo(),
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<12001)
        SELECT i, 'Казань, \"город\"' AS name, NULL AS missing, '001' AS code FROM n"
                .into(),
        )
    }

    #[test]
    fn full_json_preserves_documents_from_shared_and_owned_rows() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        let progress = Progress::default();
        let mut output = Output::new(&mut file, Format::Json, &progress)?;
        output.columns(vec!["document".into()])?;
        output.row(vec![Cell::new(r#"{"id":1}"#, Kind::Document)])?;
        output.shared_row(Arc::new(vec![Cell::new(
            r#"{"id":2,"note":"тест","missing":null}"#,
            Kind::Document,
        )]))?;
        output.finish()?;
        std::io::Seek::rewind(&mut file)?;
        let rows: serde_json::Value = serde_json::from_reader(file)?;
        assert_eq!(
            rows,
            serde_json::json!([{"id":1}, {"id":2, "note":"тест", "missing":null}])
        );
        assert_eq!(progress.written.load(Relaxed), 2);
        Ok(())
    }

    #[test]
    fn large_files_are_complete_and_readable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for format in [Format::Json, Format::Csv, Format::Xlsx] {
            let path = dir
                .path()
                .join("выгрузка")
                .with_extension(format.extension());
            let progress = Progress::default();
            assert_eq!(save(&path, format, many(), &progress)?, 12001);
            match format {
                Format::Json => {
                    let rows: Vec<serde_json::Value> = serde_json::from_reader(File::open(path)?)?;
                    assert_eq!(rows.len(), 12001);
                    assert_eq!(rows[12000]["i"], 12001);
                    assert_eq!(rows[0]["code"], "001");
                    assert!(rows[0]["missing"].is_null());
                }
                Format::Csv => {
                    let mut reader = csv::Reader::from_path(path)?;
                    assert_eq!(reader.headers()?.get(0), Some("i"));
                    let mut rows = reader.records();
                    let first = rows.next().unwrap()?;
                    assert_eq!(&first[1], "Казань, \"город\"");
                    assert_eq!(&first[2], "");
                    assert_eq!(&first[3], "001");
                    assert_eq!(rows.count(), 12000);
                }
                Format::Xlsx => {
                    let mut zip = zip::ZipArchive::new(File::open(path)?)?;
                    let mut xml = String::new();
                    zip.by_name("xl/worksheets/sheet1.xml")?
                        .read_to_string(&mut xml)?;
                    assert_eq!(xml.matches("<row ").count(), 12002);
                    assert!(xml.contains("A12002") && xml.contains("<v>12001</v>"));
                    assert!(xml.contains("Казань") && xml.contains("001"));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn csv_uses_visible_columns_in_pinned_order() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("projection.csv");
        let grid =
            Arc::new(Source::demo().query("SELECT 1 a, 2 hidden, 3 c UNION ALL SELECT 4, 5, 6")?);
        save(
            &path,
            Format::Csv,
            Rows::Visible(grid, vec![1, 0], vec![2, 0]),
            &Progress::default(),
        )?;
        let mut reader = csv::Reader::from_path(path)?;
        assert_eq!(reader.headers()?.iter().collect::<Vec<_>>(), ["c", "a"]);
        let records = reader.records().collect::<Result<Vec<_>, _>>()?;
        assert_eq!(records[0].iter().collect::<Vec<_>>(), ["6", "4"]);
        assert_eq!(records[1].iter().collect::<Vec<_>>(), ["3", "1"]);
        Ok(())
    }

    #[test]
    fn exports_boolean_spelling_from_all_drivers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut grid = Grid::default();
        grid.columns = vec!["flag".into()];
        grid.rows = ["true", "false", "t", "f", "1", "0"]
            .into_iter()
            .map(|value| Arc::new(vec![Cell::new(value, Kind::Bool)]))
            .collect();
        let grid = Arc::new(grid);
        for format in [Format::Json, Format::Xlsx] {
            let path = dir.path().join(format!("flags.{}", format.extension()));
            let rows = Rows::Visible(grid.clone(), (0..6).collect(), vec![0]);
            save(&path, format, rows, &Progress::default())?;
            if matches!(format, Format::Json) {
                let values: Vec<serde_json::Value> = serde_json::from_reader(File::open(path)?)?;
                for (i, v) in values.iter().enumerate() {
                    assert_eq!(v["flag"], i % 2 == 0);
                }
            } else {
                let mut zip = zip::ZipArchive::new(File::open(path)?)?;
                let mut xml = String::new();
                zip.by_name("xl/worksheets/sheet1.xml")?
                    .read_to_string(&mut xml)?;
                for i in 0..6 {
                    assert!(xml.contains(&format!(
                        "r=\"A{}\" t=\"b\"><v>{}</v>",
                        i + 2,
                        1 - i % 2
                    )));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn visible_order_types_and_duplicate_columns() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("filtered.json");
        let grid=Arc::new(Source::demo().query("SELECT id, 'NULL' AS x, NULL AS x, 'a'||char(10)||'b' AS txt FROM customers ORDER BY id")?);
        save(
            &path,
            Format::Json,
            Rows::Visible(grid, vec![2, 0], vec![0, 1, 2, 3]),
            &Progress::default(),
        )?;
        let rows: Vec<serde_json::Value> = serde_json::from_reader(File::open(path)?)?;
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            serde_json::json!({"id":3,"x":"NULL","x_2":null,"txt":"a\nb"})
        );
        assert_eq!(rows[1]["id"], 1);
        Ok(())
    }

    #[test]
    fn cancellation_and_failure_preserve_previous_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("existing.csv");
        fs::write(&path, "previous")?;
        let progress = Progress::default();
        progress.cancelled.store(true, Relaxed);
        assert!(save(&path, Format::Csv, many(), &progress).is_err());
        let err = Rows::all(
            Source::demo(),
            "SELECT 1 UNION ALL SELECT abs(-9223372036854775808)".into(),
        );
        assert!(save(&path, Format::Csv, err, &Progress::default()).is_err());
        assert_eq!(fs::read_to_string(&path)?, "previous");
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn csv_escapes_spreadsheet_formulas_and_not_numbers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("safe.csv");
        let rows = Rows::all(
            Source::demo(),
            "SELECT '=2+2' AS formula,-10 AS amount".into(),
        );
        save(&path, Format::Csv, rows, &Progress::default())?;
        let record = csv::Reader::from_path(path)?.records().next().unwrap()?;
        assert_eq!(&record[0], "'=2+2");
        assert_eq!(&record[1], "-10");
        Ok(())
    }
    #[test]
    #[ignore = "Requires PostgreSQL"]
    fn postgres_error_after_partial_export_preserves_previous_file() -> Result<()> {
        let source = dbhero_engine::lab::postgres()?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("existing.json");
        fs::write(&path, "previous")?;
        let progress = Progress::default();
        // Division by zero in a later FETCH, after some rows have been written.
        let rows = Rows::all(
            source,
            "SELECT i, 42 / (i - 600) FROM generate_series(1, 1000) AS i".into(),
        );
        assert!(save(&path, Format::Json, rows, &progress).is_err());
        assert!((1..600).contains(&progress.written.load(Relaxed)));
        assert_eq!(fs::read_to_string(&path)?, "previous");
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    #[ignore = "Requires PostgreSQL"]
    fn exported_page_pages_through_the_remaining_rows() -> Result<()> {
        let source = dbhero_engine::lab::postgres()?;
        let qualified = source.table_name("public", "customers");
        let page = source.page(
            dbhero_engine::Read {
                sql: format!(
                    "SELECT id,label,city,payload,raw,NULL AS missing FROM {qualified} ORDER BY id"
                ),
                offset: 200,
                limit: 100,
                browse: Some(Default::default()),
                ..Default::default()
            },
            &dbhero_engine::Cancel::default(),
        )?;
        let mut next = page.request.clone();
        next.offset = 1200;
        let last = source.page(next, &dbhero_engine::Cancel::default())?;
        assert_eq!(last.rows.len(), 5);
        assert!(!last.truncated);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("all.json");
        assert_eq!(
            save(
                &path,
                Format::Json,
                Rows::all(source.clone(), last.request),
                &Progress::default()
            )?,
            1205
        );
        let values: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        assert_eq!(values[1204]["id"], 1205);
        assert!(values[0]["missing"].is_null());
        Ok(())
    }
}
