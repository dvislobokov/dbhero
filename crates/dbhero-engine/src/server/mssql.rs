use super::*;
#[cfg(all(windows, feature = "odbc"))]
mod local;
mod tcp;

pub(super) enum Session {
    Tcp(Box<tcp::Session>),
    #[cfg(all(windows, feature = "odbc"))]
    Shared(local::Session),
}

impl Session {
    pub(super) fn in_transaction(&self) -> Option<bool> {
        match self {
            Self::Tcp(client) => Some(client.in_transaction()),
            #[cfg(all(windows, feature = "odbc"))]
            Self::Shared(_) => None,
        }
    }

    pub(super) fn usable_after(&self, error: &anyhow::Error) -> bool {
        match self {
            Self::Tcp(_) => {
                error.is::<tcp::Interrupted>()
                    || matches!(
                        error.downcast_ref::<tiberius::error::Error>(),
                        Some(tiberius::error::Error::Server(_))
                    )
            }
            #[cfg(all(windows, feature = "odbc"))]
            Self::Shared(_) => matches!(error.downcast_ref::<odbc_api::Error>(),
                Some(odbc_api::Error::Diagnostics { record, .. })
                    if !record.state.as_str().starts_with("08")),
        }
    }

    pub fn connect(profile: &Profile) -> Result<Self> {
        Self::open(profile, true)
    }

    pub(super) fn open(profile: &Profile, read_only: bool) -> Result<Self> {
        if profile.options.shared_memory {
            #[cfg(all(windows, feature = "odbc"))]
            return Ok(Self::Shared(local::Session::open(profile)?));
            #[cfg(all(windows, not(feature = "odbc")))]
            bail!(tr::driver_unavailable());
            #[cfg(not(windows))]
            bail!(tr::ms_windows_only());
        }
        Ok(Self::Tcp(Box::new(tcp::Session::open(profile, read_only)?)))
    }

    pub(super) fn for_create(profile: &Profile) -> Result<Self> {
        let mut session = Self::open(profile, false)?;
        let timeout = match &mut session {
            Self::Tcp(c) => &mut c.timeout,
            #[cfg(all(windows, feature = "odbc"))]
            Self::Shared(c) => &mut c.timeout,
        };
        timeout.get_or_insert(Duration::from_secs(30));
        Ok(session)
    }

    pub(super) fn cancel_ddl(&mut self) {
        match self {
            Self::Tcp(c) => c.cancel_ddl(),
            #[cfg(all(windows, feature = "odbc"))]
            Self::Shared(_) => {} // ODBC cancels on SQL_ATTR_QUERY_TIMEOUT.
        }
    }

    pub fn metadata(&mut self, sql: &str, values: &[&str]) -> Result<Vec<Vec<String>>> {
        self.metadata_cancel(sql, values, &Cancel::default())
    }

    pub(super) fn metadata_cancel(
        &mut self,
        sql: &str,
        values: &[&str],
        cancel: &Cancel,
    ) -> Result<Vec<Vec<String>>> {
        match self {
            Self::Tcp(c) => c.metadata_cancel(sql, values, cancel),
            #[cfg(all(windows, feature = "odbc"))]
            Self::Shared(c) => c.metadata_cancel(sql, values, cancel),
        }
    }

    pub(super) fn command(&mut self, sql: &str) -> Result<()> {
        match self {
            Self::Tcp(c) => c.command(sql),
            #[cfg(all(windows, feature = "odbc"))]
            Self::Shared(c) => c.command(sql),
        }
    }

    pub(super) fn batch(
        &mut self,
        sql: &str,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<()> {
        match self {
            Self::Tcp(c) => c.batch(sql, cancel, sink),
            #[cfg(all(windows, feature = "odbc"))]
            Self::Shared(c) => c.batch(sql, cancel, sink),
        }
    }

    pub fn scan(
        &mut self,
        read: &Read,
        preview: bool,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<()> {
        // Only the isolated, read-only table preview and export path uses
        // ROWCOUNT and an enclosing transaction. Never alter console state.
        let paged = preview && read.browse.is_some();
        let count = if preview && !paged {
            i32::try_from(read.end()?).context(tr::invalid_page())?
        } else {
            0
        };
        self.command(&format!(
            "SET NOCOUNT ON; SET ROWCOUNT {count}; BEGIN TRANSACTION;"
        ))?;
        let sql = if paged {
            format!(
                "{} OFFSET {} ROWS FETCH NEXT {} ROWS ONLY",
                read.text(),
                read.offset,
                read.limit + 1
            )
        } else {
            read.text().to_owned()
        };
        let mut page = Page {
            inner: sink,
            skip: if preview && !paged { read.offset } else { 0 },
            received: false,
        };
        self.batch(&sql, cancel, &mut page)?;
        self.command("ROLLBACK TRANSACTION")?;
        ensure!(page.received, tr::one_statement());
        Ok(())
    }
}

struct Page<'a> {
    inner: &'a mut dyn RowSink,
    skip: usize,
    received: bool,
}
impl RowSink for Page<'_> {
    fn columns(&mut self, names: Vec<String>) -> Result<()> {
        ensure!(!self.received, tr::one_statement());
        self.received = true;
        self.inner.columns(names)
    }
    fn temporal_columns(&mut self, types: Vec<Option<Temporal>>) {
        self.inner.temporal_columns(types)
    }
    fn row(&mut self, cells: Vec<Cell>) -> Result<()> {
        if self.skip > 0 {
            self.skip -= 1;
            return Ok(());
        }
        self.inner.row(cells)
    }
}
impl edit::Transaction for Session {
    fn compare(&mut self, sql: &edit::Sql, original: &[Cell]) -> Result<bool> {
        match self {
            Self::Tcp(c) => c.compare(sql, original),
            #[cfg(all(windows, feature = "odbc"))]
            Self::Shared(c) => c.compare(sql, original),
        }
    }
    fn write(&mut self, sql: &edit::Sql) -> Result<u64> {
        match self {
            Self::Tcp(c) => c.write(sql),
            #[cfg(all(windows, feature = "odbc"))]
            Self::Shared(c) => c.write(sql),
        }
    }
}
