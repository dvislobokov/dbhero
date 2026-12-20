//! Build input entities once per selection. Stale input and popup events are
//! ignored after changing objects or moving back from the review page.
use super::{draft::Members, *};
use gpui_component::{
    Disableable, IndexPath,
    checkbox::Checkbox,
    input::InputEvent,
    scroll::ScrollableElement,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};

#[derive(Clone)]
struct Choice {
    title: SharedString,
    value: String,
}
impl Choice {
    fn new(title: impl Into<SharedString>, value: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            value: value.into(),
        }
    }
    fn same(value: &str) -> Self {
        Self::new(value.to_owned(), value)
    }
}
impl SelectItem for Choice {
    type Value = String;
    fn title(&self) -> SharedString {
        self.title.clone()
    }
    fn value(&self) -> &String {
        &self.value
    }
}
type OptionsList = SearchableVec<Choice>;
type Selector = Entity<SelectState<OptionsList>>;
type Flag = fn(&mut Design, usize, bool);

enum Control {
    Text {
        label: &'static str,
        field: Entity<InputState>,
        types: Option<Selector>,
    },
    Select {
        label: &'static str,
        field: Selector,
    },
    Flag {
        label: &'static str,
        value: bool,
        change: Flag,
        enabled: fn(&Design, usize) -> bool,
    },
    Members {
        label: &'static str,
        kind: Members,
        picker: Option<Selector>,
    },
    Note(&'static str),
    Heading(&'static str),
    Quick,
}

#[derive(Default)]
pub(super) struct Form {
    rows: Vec<Control>,
    pub first: Option<Entity<InputState>>,
}

struct Builder<'a, 'b> {
    form: Form,
    generation: u64,
    index: usize,
    w: &'a mut Window,
    cx: &'a mut Context<'b, Designer>,
}

fn select(
    choices: Vec<Choice>,
    selected: Option<&str>,
    w: &mut Window,
    cx: &mut Context<Designer>,
) -> Selector {
    let searchable = choices.len() > 7;
    let index = selected
        .and_then(|v| choices.iter().position(|c| c.value == v))
        .map(IndexPath::new);
    cx.new(|cx| SelectState::new(SearchableVec::new(choices), index, w, cx).searchable(searchable))
}
fn options(values: &[&str]) -> Vec<Choice> {
    values.iter().map(|s| Choice::same(s)).collect()
}
fn defaulted(label: &'static str, names: &[String]) -> Vec<Choice> {
    std::iter::once(Choice::new(label, ""))
        .chain(names.iter().map(|n| Choice::same(n)))
        .collect()
}

impl Builder<'_, '_> {
    fn text(
        &mut self,
        label: &'static str,
        value: &str,
        placeholder: &'static str,
        edit: impl Fn(&mut Design, usize, String) + 'static,
    ) {
        let w = &mut *self.w;
        let field = self.cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(placeholder)
                .default_value(value.to_owned())
        });
        self.form.first.get_or_insert_with(|| field.clone());
        let index = self.index;
        let generation = self.generation;
        let line = self.form.rows.len();
        self.cx
            .subscribe_in(&field, w, move |v, input, event: &InputEvent, w, cx| {
                if !v.can_edit() || generation != v.generation {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        edit(&mut v.design, index, input.read(cx).value().to_string());
                        v.changed(w, cx);
                    }
                    InputEvent::Focus => {
                        v.fields_scroll.scroll_to_item(line);
                        cx.notify();
                    }
                    _ => {}
                }
            })
            .detach();
        self.form.rows.push(Control::Text {
            label,
            field,
            types: None,
        });
    }

    fn type_field(&mut self, d: &Design, names: &[String]) {
        let column = &d.columns[self.index];
        if d.dialect == Dialect::Sqlite && d.strict {
            self.choice(
                msg::type_name(),
                &column.data_type.trim().to_ascii_uppercase(),
                options(&["INTEGER", "INT", "REAL", "TEXT", "BLOB", "ANY"]),
                |d, i, ty| d.columns[i].data_type = ty,
            );
            return;
        }
        let hint = match d.dialect {
            Dialect::Sqlite => "TEXT",
            Dialect::Ms => "nvarchar(255)",
            Dialect::Mysql | Dialect::Maria => "VARCHAR(255)",
            _ => "numeric(12, 2)",
        };
        self.text(msg::type_name(), &column.data_type, hint, |d, i, t| {
            d.columns[i].data_type = t
        });
        if names.is_empty() {
            return;
        }
        let Control::Text { field, types, .. } = self.form.rows.last_mut().unwrap() else {
            unreachable!()
        };
        let menu = select(
            names
                .iter()
                .map(|n| match draft::type_alias(n) {
                    Some(alias) if d.dialect == Dialect::Pg => {
                        Choice::new(format!("{n}  ({alias})"), n)
                    }
                    _ => Choice::same(n),
                })
                .collect(),
            None,
            self.w,
            self.cx,
        );
        let input = field.clone();
        let generation = self.generation;
        self.cx
            .subscribe_in(
                &menu,
                self.w,
                move |v, menu, event: &SelectEvent<OptionsList>, w, cx| {
                    if v.can_edit()
                        && generation == v.generation
                        && let SelectEvent::Confirm(Some(ty)) = event
                    {
                        menu.update(cx, |menu, cx| menu.set_selected_index(None, w, cx));
                        input.update(cx, |field, cx| {
                            field.set_value(ty.clone(), w, cx);
                            field.focus(w, cx);
                        });
                    }
                },
            )
            .detach();
        *types = Some(menu);
    }

    fn choice(
        &mut self,
        label: &'static str,
        value: &str,
        choices: Vec<Choice>,
        change: impl Fn(&mut Design, usize, String) + 'static,
    ) {
        self.designer_choice(label, value, choices, move |v, i, value| {
            change(&mut v.design, i, value)
        });
    }

    fn designer_choice(
        &mut self,
        label: &'static str,
        value: &str,
        choices: Vec<Choice>,
        change: impl Fn(&mut Designer, usize, String) + 'static,
    ) {
        let field = select(choices, Some(value), self.w, self.cx);
        let i = self.index;
        let generation = self.generation;
        self.cx
            .subscribe_in(
                &field,
                self.w,
                move |v, _, event: &SelectEvent<OptionsList>, w, cx| {
                    if v.can_edit()
                        && generation == v.generation
                        && let SelectEvent::Confirm(Some(value)) = event
                    {
                        change(v, i, value.clone());
                        v.updated_field(w, cx);
                    }
                },
            )
            .detach();
        self.form.rows.push(Control::Select { label, field });
    }

    fn flag(&mut self, label: &'static str, value: bool, change: Flag) {
        self.flag_if(label, value, |_, _| true, change);
    }

    fn flag_if(
        &mut self,
        label: &'static str,
        value: bool,
        enabled: fn(&Design, usize) -> bool,
        change: Flag,
    ) {
        self.form.rows.push(Control::Flag {
            label,
            value,
            enabled,
            change,
        });
    }

    fn members(&mut self, label: &'static str, kind: Members, d: &Design, names: &[String]) {
        let chosen = kind.get(d, self.index);
        let choices = names
            .iter()
            .filter(|n| !chosen.contains(n))
            .map(|n| Choice::same(n))
            .collect::<Vec<_>>();
        let mut picker = None;
        if !choices.is_empty() {
            let menu = select(choices, None, self.w, self.cx);
            let generation = self.generation;
            let index = self.index;
            self.cx
                .subscribe_in(
                    &menu,
                    self.w,
                    move |v, _, event: &SelectEvent<OptionsList>, w, cx| {
                        if v.can_edit()
                            && generation == v.generation
                            && let SelectEvent::Confirm(Some(name)) = event
                        {
                            kind.toggle(&mut v.design, index, name);
                            v.updated_field(w, cx);
                        }
                    },
                )
                .detach();
            picker = Some(menu);
        }
        self.form.rows.push(Control::Members {
            label,
            kind,
            picker,
        });
    }

    fn note(&mut self, label: &'static str) {
        self.form.rows.push(Control::Note(label))
    }
    fn heading(&mut self, label: &'static str) {
        self.form.rows.push(Control::Heading(label))
    }

    fn table(&mut self, d: &Design, opts: &Options) {
        self.text(msg::name(), &d.name, "table_name", |d, _, value| {
            for fk in &mut d.foreign_keys {
                if !d.name.is_empty() && fk.ref_schema == d.schema && fk.ref_table == d.name {
                    fk.ref_table = value.clone();
                }
            }
            d.name = value;
        });
        if d.dialect == Dialect::Pg || d.dialect.mysql() {
            self.text(msg::comment(), &d.comment, msg::optional(), |d, _, v| {
                d.comment = v
            });
        }
        if d.dialect != Dialect::Pg {
            if d.columns.is_empty() {
                self.form.rows.push(Control::Quick);
            }
            if d.dialect == Dialect::Sqlite {
                self.heading(msg::storage_section());
                self.flag("STRICT", d.strict, |d, _, on| d.strict = on);
                self.note(msg::strict_hint());
                self.flag_if(
                    "WITHOUT ROWID",
                    d.without_rowid,
                    |d, _| d.without_rowid || d.columns.iter().all(|c| c.identity.is_empty()),
                    |d, _, on| d.without_rowid = on,
                );
                self.note(if d.columns.iter().any(|c| !c.identity.is_empty()) {
                    msg::rowid_exclusive()
                } else {
                    msg::rowid_hint()
                });
            } else if d.dialect.mysql() {
                self.note(msg::mysql_engine());
            }
            return;
        }
        self.choice(
            msg::persistence(),
            if d.unlogged { "unlogged" } else { "" },
            vec![
                Choice::new(msg::persistent(), ""),
                Choice::new(msg::unlogged(), "unlogged"),
            ],
            |d, _, v| d.unlogged = !v.is_empty(),
        );
        if d.unlogged {
            self.note(msg::unlogged_warning())
        }
        self.choice(
            msg::owner(),
            &d.owner,
            defaulted(msg::current_user(), &opts.roles),
            |d, _, v| d.owner = v,
        );
        if d.columns.is_empty() {
            self.form.rows.push(Control::Quick);
        }
        self.heading(msg::storage_section());
        self.choice(
            msg::partition(),
            &d.partition_by,
            vec![
                Choice::new(msg::none(), ""),
                Choice::same("RANGE"),
                Choice::same("LIST"),
                Choice::same("HASH"),
            ],
            |d, _, v| {
                if v.is_empty() {
                    d.partition_key.clear();
                }
                d.partition_by = v;
            },
        );
        if !d.partition_by.is_empty() {
            self.text(
                msg::partition_key(),
                &d.partition_key,
                "created_at",
                |d, _, v| d.partition_key = v,
            );
            self.note(msg::partition_tip());
        }
        self.text(
            msg::options(),
            &d.storage,
            "fillfactor=80, autovacuum_enabled=true",
            |d, _, v| d.storage = v,
        );
        self.choice(
            msg::table_access(),
            &d.access_method,
            defaulted(msg::server_default(), &opts.access_methods),
            |d, _, v| d.access_method = v,
        );
        self.choice(
            msg::tablespace(),
            &d.tablespace,
            defaulted(msg::server_default(), &opts.tablespaces),
            |d, _, v| d.tablespace = v,
        );
    }

    fn column(&mut self, v: &Designer, opts: &Options) {
        let d = &v.design;
        let col = &d.columns[self.index];
        let computed = v.column_drafts[self.index].computed;
        let last_name = std::cell::RefCell::new(col.name.clone());
        self.text(msg::name(), &col.name, "column_name", move |d, i, new| {
            let mut old = last_name.borrow_mut();
            if !new.is_empty()
                && !d
                    .columns
                    .iter()
                    .enumerate()
                    .any(|(j, c)| j != i && c.name == new)
            {
                if !old.is_empty()
                    && !d
                        .columns
                        .iter()
                        .enumerate()
                        .any(|(j, c)| j != i && c.name == *old)
                {
                    draft::rename_column(d, &old, &new);
                }
                old.clone_from(&new);
            }
            d.columns[i].name = new;
        });
        if d.dialect != Dialect::Pg {
            self.designer_choice(
                msg::source(),
                if computed { "computed" } else { "" },
                vec![
                    Choice::new(msg::ordinary(), ""),
                    Choice::new(
                        if d.dialect == Dialect::Ms {
                            msg::computed()
                        } else {
                            msg::generated()
                        },
                        "computed",
                    ),
                ],
                |v, i, mode| v.column_drafts[i].set_computed(&mut v.design, i, !mode.is_empty()),
            );
        }
        if !computed || d.dialect != Dialect::Ms {
            self.type_field(d, &opts.types);
        }
        if d.dialect == Dialect::Pg || d.dialect.mysql() {
            self.text(msg::comment(), &col.comment, msg::optional(), |d, i, v| {
                d.columns[i].comment = v
            });
        }
        if !computed || !matches!(d.dialect, Dialect::Ms | Dialect::Maria) {
            self.flag(msg::not_null(), col.not_null, |d, i, on| {
                d.columns[i].not_null = on
            });
        }
        let primary = d
            .keys
            .iter()
            .any(|k| k.primary && k.columns.contains(&col.name));
        if primary || v.column_drafts[self.index].accepts_primary(d.dialect) {
            self.flag_if(
                msg::pk_column(),
                primary,
                |d, i| !d.columns[i].name.is_empty(),
                |d, i, on| {
                    let name = d.columns[i].name.clone();
                    if name.is_empty() {
                        return;
                    }
                    if let Some(at) = d.keys.iter().position(|k| k.primary) {
                        let columns = &mut d.keys[at].columns;
                        columns.retain(|n| n != &name);
                        if on {
                            columns.push(name);
                        }
                        if columns.is_empty() {
                            d.keys.remove(at);
                        }
                    } else if on {
                        d.keys.push(dbhero_engine::create::Key {
                            primary: true,
                            columns: vec![name],
                            ..Default::default()
                        });
                    }
                },
            );
        }
        self.heading(msg::value());
        if computed {
            self.text(
                msg::expression(),
                &col.generated,
                "quantity * price",
                |d, i, v| d.columns[i].generated = v,
            );
            return;
        }
        if d.dialect != Dialect::Pg {
            let identity = match d.dialect {
                Dialect::Sqlite => "AUTOINCREMENT",
                Dialect::Ms => "IDENTITY (1, 1)",
                _ => "AUTO_INCREMENT",
            };
            if !d.without_rowid || !col.identity.is_empty() {
                self.flag_if(
                    identity,
                    !col.identity.is_empty(),
                    draft::auto_increment_allowed,
                    |d, i, on| {
                        d.columns[i].identity = if !on {
                            String::new()
                        } else {
                            match d.dialect {
                                Dialect::Sqlite => "AUTOINCREMENT",
                                Dialect::Ms => "IDENTITY",
                                _ => "AUTO_INCREMENT",
                            }
                            .into()
                        }
                    },
                );
                if d.dialect == Dialect::Sqlite {
                    self.note(msg::sqlite_auto());
                } else if d.dialect.mysql() && !col.identity.is_empty() {
                    self.note(msg::mysql_identity());
                }
            }
            if col.identity.is_empty() {
                self.text(
                    msg::default_value(),
                    &col.default,
                    "CURRENT_TIMESTAMP",
                    |d, i, v| d.columns[i].default = v,
                );
            }
            return;
        }
        self.choice(
            msg::identity(),
            &col.identity,
            vec![
                Choice::new(msg::none(), ""),
                Choice::same("ALWAYS"),
                Choice::same("BY DEFAULT"),
            ],
            |d, i, v| d.columns[i].identity = v,
        );
        self.text(msg::default_value(), &col.default, "now()", |d, i, v| {
            d.columns[i].default = v
        });
        self.text(
            msg::generated(),
            &col.generated,
            "quantity * price",
            |d, i, v| d.columns[i].generated = v,
        );
        self.note(msg::exclusive());
    }

    fn deferral(&mut self, key: bool, deferrable: bool, deferred: bool) {
        if key {
            self.flag(msg::defer(), deferrable, |d, i, on| {
                d.keys[i].deferrable = on;
                if !on {
                    d.keys[i].initially_deferred = false;
                }
            });
            if deferrable {
                self.flag(msg::defer_initial(), deferred, |d, i, on| {
                    d.keys[i].initially_deferred = on
                });
            }
        } else {
            self.flag(msg::defer(), deferrable, |d, i, on| {
                d.foreign_keys[i].deferrable = on;
                if !on {
                    d.foreign_keys[i].initially_deferred = false;
                }
            });
            if deferrable {
                self.flag(msg::defer_initial(), deferred, |d, i, on| {
                    d.foreign_keys[i].initially_deferred = on
                });
            }
        }
    }

    fn foreign(&mut self, v: &Designer, names: &[String]) {
        let d = &v.design;
        let fk = &d.foreign_keys[self.index];
        let workspace = v.workspace.read(self.cx);
        let mut tables = workspace
            .tables
            .iter()
            .filter(|t| !t.view && t.schema == fk.ref_schema)
            .map(|t| Choice::same(&t.name))
            .collect::<Vec<_>>();
        if fk.ref_schema == d.schema
            && !d.name.is_empty()
            && !tables.iter().any(|t| t.value == d.name)
        {
            tables.insert(0, Choice::same(&d.name));
        }
        self.text(msg::name(), &fk.name, msg::name_automatic(), |d, i, v| {
            d.foreign_keys[i].name = v
        });
        self.members(msg::columns(), Members::Local, d, names);
        self.heading(msg::reference());
        if d.dialect != Dialect::Sqlite {
            let schemas = v
                .workspace
                .read(self.cx)
                .catalog
                .schemas
                .iter()
                .map(|s| Choice::same(&s.0))
                .collect();
            let label = if d.dialect.mysql() {
                msg::mysql_target()
            } else {
                msg::ref_schema()
            };
            self.choice(label, &fk.ref_schema, schemas, |d, i, v| {
                let fk = &mut d.foreign_keys[i];
                if v != fk.ref_schema {
                    fk.ref_schema = v;
                    fk.ref_table.clear();
                    fk.ref_columns.clear();
                }
            });
        }
        self.choice(msg::ref_table(), &fk.ref_table, tables, |d, i, v| {
            let fk = &mut d.foreign_keys[i];
            if v != fk.ref_table {
                fk.ref_table = v;
                fk.ref_columns.clear();
            }
        });
        if fk.ref_table.is_empty() {
            self.note(msg::select_ref());
        } else {
            if fk.ref_schema == d.schema && fk.ref_table == d.name {
                self.members(msg::ref_columns(), Members::Remote, d, names);
            } else {
                match v
                    .references
                    .get(&(fk.ref_schema.clone(), fk.ref_table.clone()))
                {
                    Some(Reference::Fields(columns)) => {
                        self.members(msg::ref_columns(), Members::Remote, d, columns)
                    }
                    Some(Reference::Failed) => self.note(if d.dialect.mysql() {
                        msg::mysql_ref_failed()
                    } else {
                        msg::ref_failed()
                    }),
                    _ => self.note(msg::ref_pending()),
                }
            }
            self.note(if d.dialect.mysql() {
                msg::mysql_required()
            } else {
                msg::ref_default()
            });
        }
        let actions = || options(draft::actions(d.dialect));
        let action = |s: &str| {
            if s.is_empty() {
                "NO ACTION".to_owned()
            } else {
                s.to_owned()
            }
        };
        self.choice("ON UPDATE", &action(&fk.on_update), actions(), |d, i, v| {
            d.foreign_keys[i].on_update = v
        });
        self.choice("ON DELETE", &action(&fk.on_delete), actions(), |d, i, v| {
            d.foreign_keys[i].on_delete = v
        });
        if matches!(d.dialect, Dialect::Pg | Dialect::Sqlite) {
            self.deferral(false, fk.deferrable, fk.initially_deferred);
        }
    }
}

impl Form {
    pub fn boundary(&self, backwards: bool, cx: &App) -> Option<FocusHandle> {
        let mut fields = self.rows.iter().filter_map(|row| match row {
            Control::Text { field, .. } => Some(field.focus_handle(cx)),
            Control::Select { field, .. }
            | Control::Members {
                picker: Some(field),
                ..
            } => Some(field.focus_handle(cx)),
            _ => None,
        });
        if backwards {
            fields.next_back()
        } else {
            fields.next()
        }
    }

    pub fn build(v: &Designer, w: &mut Window, cx: &mut Context<Designer>) -> Self {
        let Some(opts) = &v.options else {
            return Self::default();
        };
        let d = &v.design;
        let i = v.selected.index;
        let names = || {
            let primary = v.selected.group == Group::Keys && d.keys[i].primary;
            d.columns
                .iter()
                .zip(&v.column_drafts)
                .filter(|(c, state)| {
                    !c.name.is_empty() && (!primary || state.accepts_primary(d.dialect))
                })
                .map(|(c, _)| c.name.clone())
                .collect::<Vec<_>>()
        };
        let mut b = Builder {
            form: Form::default(),
            generation: v.generation,
            index: i,
            w,
            cx,
        };
        match v.selected.group {
            Group::Table => b.table(d, opts),
            Group::Columns => b.column(v, opts),
            Group::Keys => {
                let key = &d.keys[i];
                if !key.primary || !d.dialect.mysql() {
                    b.text(msg::name(), &key.name, msg::name_automatic(), |d, i, t| {
                        d.keys[i].name = t
                    });
                }
                b.choice(
                    msg::key_type(),
                    if key.primary { "pk" } else { "uk" },
                    vec![
                        Choice::new(msg::primary_key(), "pk"),
                        Choice::new(msg::unique_key(), "uk"),
                    ],
                    |d, i, v| {
                        d.keys[i].primary = v == "pk";
                        if d.dialect.mysql() && d.keys[i].primary {
                            d.keys[i].name.clear();
                        }
                    },
                );
                b.members(msg::columns(), Members::Key, d, &names());
                b.note(msg::member_tip());
                if d.dialect == Dialect::Pg {
                    b.deferral(true, key.deferrable, key.initially_deferred);
                }
            }
            Group::Foreign => b.foreign(v, &names()),
            Group::Indexes => {
                let ix = &d.indexes[i];
                b.text(msg::name(), &ix.name, msg::name_automatic(), |d, i, v| {
                    d.indexes[i].name = v
                });
                if d.dialect == Dialect::Pg {
                    b.choice(
                        msg::index_method(),
                        &ix.method,
                        defaulted(msg::server_default(), &opts.index_methods),
                        |d, i, v| d.indexes[i].method = v,
                    );
                }
                b.flag(msg::unique(), ix.unique, |d, i, on| {
                    d.indexes[i].unique = on
                });
                let mut keys = names();
                keys.retain(|n| !ix.include.contains(n));
                b.members(msg::columns(), Members::Index, d, &keys);
                b.note(msg::member_tip());
                if matches!(d.dialect, Dialect::Pg | Dialect::Ms) {
                    let mut include = names();
                    include.retain(|n| !ix.columns.contains(n));
                    b.members(msg::include(), Members::Include, d, &include);
                }
                if !d.dialect.mysql() {
                    b.text(
                        msg::predicate(),
                        &ix.predicate,
                        "deleted_at IS NULL",
                        |d, i, v| d.indexes[i].predicate = v,
                    );
                }
            }
            Group::Checks => {
                let check = &d.checks[i];
                b.text(
                    msg::name(),
                    &check.name,
                    msg::name_automatic(),
                    |d, i, v| d.checks[i].name = v,
                );
                b.text(
                    msg::expression(),
                    &check.expression,
                    msg::expression_hint(),
                    |d, i, v| d.checks[i].expression = v,
                );
            }
            Group::Grants => {
                let grant = &d.grants[i];
                let roles = std::iter::once(Choice::same("PUBLIC"))
                    .chain(
                        opts.roles
                            .iter()
                            .filter(|s| *s != "PUBLIC")
                            .map(|s| Choice::same(s)),
                    )
                    .collect();
                b.choice(msg::role(), &grant.role, roles, |d, i, v| {
                    if v == "PUBLIC" {
                        d.grants[i].grant_option = false;
                    }
                    d.grants[i].role = v;
                });
                if grant.role == "PUBLIC" {
                    b.note(msg::public_hint());
                }
                let privileges = [
                    "SELECT",
                    "INSERT",
                    "UPDATE",
                    "DELETE",
                    "TRUNCATE",
                    "REFERENCES",
                    "TRIGGER",
                    "ALL",
                ]
                .map(str::to_owned);
                b.members(msg::permissions(), Members::Privileges, d, &privileges);
                if grant.role != "PUBLIC" {
                    b.flag(msg::grant_option(), grant.grant_option, |d, i, on| {
                        d.grants[i].grant_option = on
                    });
                }
            }
        }
        b.form
    }
}

impl Designer {
    fn updated_field(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.changed(w, cx);
        self.rebuild(false, w, cx);
        w.focus(&self.focus);
    }

    fn render_members(
        &self,
        row_id: usize,
        kind: Members,
        picker: Option<&Selector>,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette;
        let i = self.selected.index;
        let chosen = kind.get(&self.design, i);
        let mut stack = col().flex_1().gap_1();
        if !chosen.is_empty() {
            let mut tags = row().gap_1().flex_wrap();
            for (position, value) in chosen.iter().enumerate() {
                let name = value.clone();
                let text = if kind == Members::Privileges {
                    name.clone()
                } else {
                    format!("{} · {name}", position + 1)
                };
                tags = tags.child(
                    row()
                        .id(SharedString::from(format!("member-{row_id}-{position}")))
                        .h(px(26.))
                        .gap_1()
                        .px_2()
                        .max_w_full()
                        .bg(p.selected)
                        .text_color(p.blue)
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(move |d| d.bg(p.hover))
                        .child(div().truncate().child(text))
                        .child(glyph("close").size(px(13.)).text_color(p.blue))
                        .on_click(cx.listener(move |v, _, w, cx| {
                            if v.can_edit() {
                                kind.toggle(&mut v.design, i, &name);
                                v.updated_field(w, cx);
                            }
                        })),
                );
            }
            stack = stack.child(tags);
        }
        if let Some(menu) = picker {
            stack = stack.child(
                Select::new(menu)
                    .small()
                    .w_full()
                    .search_placeholder(msg::search())
                    .placeholder(if kind == Members::Privileges {
                        msg::add_privilege()
                    } else {
                        msg::add_selected()
                    }),
            );
        } else if chosen.is_empty() {
            stack = stack.child(
                div()
                    .text_color(p.muted)
                    .child(if kind == Members::Include {
                        msg::none()
                    } else {
                        msg::no_columns()
                    }),
            );
        }
        stack
    }

    pub(super) fn properties(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let mut fields = col()
            .id("table-properties")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.fields_scroll)
            .px_4()
            .py_2()
            .gap_2();
        let label =
            |text: &'static str| div().w(px(173.)).flex_none().text_color(p.text).child(text);
        let labelled =
            |text: &'static str| row().gap_3().min_h(px(30.)).flex_none().child(label(text));
        let short = || {
            row()
                .gap_3()
                .flex_none()
                .child(div().w(px(173.)).flex_none())
        };
        for (j, control) in self.form.rows.iter().enumerate() {
            let line = match control {
                Control::Text {
                    label,
                    field,
                    types,
                } => {
                    let mut line = labelled(label).child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(field).small().w_full()),
                    );
                    if let Some(menu) = types {
                        line = line.child(
                            div().w(px(108.)).child(
                                Select::new(menu)
                                    .small()
                                    .w_full()
                                    .menu_width(px(310.))
                                    .placeholder(msg::catalog())
                                    .search_placeholder(msg::type_search()),
                            ),
                        );
                    }
                    line
                }
                Control::Select { label, field } => labelled(label).child(
                    div().flex_1().min_w_0().child(
                        Select::new(field)
                            .small()
                            .w_full()
                            .placeholder(msg::choose())
                            .search_placeholder(msg::search()),
                    ),
                ),
                Control::Flag {
                    label,
                    value,
                    change,
                    enabled,
                } => {
                    let update = *change;
                    let generation = self.generation;
                    short().min_h(px(26.)).child(
                        Checkbox::new(("property-flag", j))
                            .disabled(!enabled(&self.design, self.selected.index))
                            .checked(*value)
                            .label(*label)
                            .on_click(cx.listener(move |v, on: &bool, w, cx| {
                                if v.can_edit() && generation == v.generation {
                                    update(&mut v.design, v.selected.index, *on);
                                    v.updated_field(w, cx);
                                }
                            })),
                    )
                }
                Control::Note(text) => short().child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_xs()
                        .text_color(p.muted)
                        .child(*text),
                ),
                Control::Heading(text) => row()
                    .flex_none()
                    .pt_2()
                    .child(bold(*text))
                    .child(div().flex_1().h(px(1.)).bg(p.line)),
                Control::Members {
                    label,
                    kind,
                    picker,
                } => labelled(label).child(self.render_members(j, *kind, picker.as_ref(), cx)),
                Control::Quick => short().child(
                    row()
                        .gap_1()
                        .flex_wrap()
                        .min_w_0()
                        .child(
                            p.button("quick-column", "plus", msg::new_column())
                                .text_color(p.blue)
                                .on_click(cx.listener(|v, _, w, cx| v.add(Group::Columns, w, cx))),
                        )
                        .child(
                            p.button("quick-id", "key", msg::quick_id())
                                .text_color(p.blue)
                                .on_click(cx.listener(|v, _, w, cx| v.add_id(w, cx))),
                        ),
                ),
            };
            fields = fields.child(line);
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(fields)
            .vertical_scrollbar(&self.fields_scroll)
    }
}
