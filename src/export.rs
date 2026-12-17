use crate::db::{Cell, Grid, Kind, RowSink, Source};
use anyhow::{Context, Result, ensure};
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
    Visible(Arc<Grid>, Vec<usize>),
    All(Source, String),
}

#[derive(Default)]
pub struct Progress {
    pub written: AtomicUsize,
    pub cancelled: AtomicBool,
}
impl Progress {
    fn check(&self) -> Result<()> {
        ensure!(!self.cancelled.load(Relaxed), "Экспорт отменён");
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
        "Укажите расширение .{}",
        format.extension()
    );
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("Укажите папку")?)?;
    let mut output = Output::new(temp.as_file_mut(), format, progress)?;
    progress.check()?;
    match rows {
        Rows::Visible(grid, indices) => {
            output.columns(grid.columns.clone())?;
            for i in indices {
                output.write_row(&grid.rows[i])?;
            }
        }
        Rows::All(source, sql) => source.scan(&sql, false, &mut output)?,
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
    Csv(csv::Writer<&'a mut File>),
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
                Writer::Csv(
                    csv::WriterBuilder::new()
                        .terminator(csv::Terminator::CRLF)
                        .from_writer(file),
                )
            }
            Format::Xlsx => {
                let mut book = Box::new(Workbook::new());
                book.add_worksheet_with_constant_memory()?
                    .set_name("Данные")?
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

    fn write_row(&mut self, cells: &[Cell]) -> Result<()> {
        self.progress.check()?;
        ensure!(
            cells.len() == self.columns.len(),
            "Изменилось количество столбцов"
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
                        Kind::Bool => serde_json::to_writer(&mut *out, &(cell.text == "t"))?,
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
                        Kind::Text => out.write_field(csv_text(cell).as_bytes())?,
                        _ => out.write_field(&cell.text)?,
                    }
                }
                out.write_record(None::<&[u8]>)?;
            }
            Writer::Excel(book, _) => {
                ensure!(
                    index < 1_048_575,
                    "Лист Excel заполнен. Для большего объёма выберите CSV или JSON."
                );
                let sheet = book.worksheet_from_index(0)?;
                let row = (index + 1) as u32;
                for (j, cell) in cells.iter().enumerate() {
                    let col = j as u16;
                    match cell.kind {
                        Kind::Null => sheet.write_blank(row, col, &Style::new())?,
                        Kind::Bool => sheet.write_boolean(row, col, cell.text == "t")?,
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
                ensure!(names.len() <= 16_384, "Слишком много столбцов для Excel");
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
        self.write_row(&cells)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Read};

    fn many() -> Rows {
        Rows::All(
            Source::Demo,
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<12001)
        SELECT i, 'Казань, \"город\"' AS name, NULL AS missing, '001' AS code FROM n"
                .into(),
        )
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
    fn visible_order_types_and_duplicate_columns() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("filtered.json");
        let grid=Arc::new(Source::Demo.query("SELECT id, 'NULL' AS x, NULL AS x, 'a'||char(10)||'b' AS txt FROM customers ORDER BY id")?);
        save(
            &path,
            Format::Json,
            Rows::Visible(grid, vec![2, 0]),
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
        let err = Rows::All(
            Source::Demo,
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
        let rows = Rows::All(
            Source::Demo,
            "SELECT '=2+2' AS formula,-10 AS amount".into(),
        );
        save(&path, Format::Csv, rows, &Progress::default())?;
        let record = csv::Reader::from_path(path)?.records().next().unwrap()?;
        assert_eq!(&record[0], "'=2+2");
        assert_eq!(&record[1], "-10");
        Ok(())
    }
}
