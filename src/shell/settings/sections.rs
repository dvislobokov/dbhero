use super::{Preferences, tr};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tab {
    General,
    Appearance,
    Editor,
    Layout,
    Values,
    Formats,
    Behavior,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Locale,
    SavedConnections,
    Theme,
    Motion,
    Panels,
    SqlBackground,
    Blur,
    Translucency,
    History,
    EditorFont,
    Suggest,
    Diagnostics,
    Keywords,
    Indent,
    PageSize,
    Position,
    Density,
    Striped,
    RowLines,
    ColumnLines,
    GridFont,
    GridSize,
    Nulls,
    Booleans,
    Preview,
    Decimal,
    Thousands,
    Dates,
    Times,
    Zone,
    Order,
    ReadOnly,
    Enter,
    Wrap,
}

impl Tab {
    pub const ALL: [Self; 7] = [
        Self::General,
        Self::Appearance,
        Self::Editor,
        Self::Layout,
        Self::Values,
        Self::Formats,
        Self::Behavior,
    ];
    pub fn is_grid(self) -> bool {
        !matches!(self, Self::General | Self::Appearance | Self::Editor)
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::General => tr::general(),
            Self::Appearance => tr::appearance(),
            Self::Editor => tr::editor(),
            Self::Layout => tr::grid_layout(),
            Self::Values => tr::grid_values(),
            Self::Formats => tr::grid_formats(),
            Self::Behavior => tr::grid_behavior(),
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::General => "settings",
            Self::Appearance => "sun",
            Self::Editor => "code",
            Self::Layout => "grid",
            Self::Values => "columns",
            Self::Formats => "cal",
            Self::Behavior => "pencil",
        }
    }
    pub fn groups(self) -> Vec<(&'static str, &'static [Field])> {
        use Field::*;
        match self {
            Self::General => vec![
                (tr::grid_interface(), &[Locale, SavedConnections]),
                (tr::history(), &[History]),
            ],
            Self::Appearance => vec![
                (tr::grid_interface(), &[Theme, Motion]),
                (
                    tr::style_transparency(),
                    &[Panels, SqlBackground, Blur, Translucency],
                ),
            ],
            Self::Editor => vec![
                (tr::editor(), &[EditorFont, Suggest, Diagnostics]),
                (tr::grid_format_sql(), &[Keywords, Indent]),
            ],
            Self::Layout => vec![
                (tr::grid_pagination(), &[PageSize, Position]),
                (tr::grid_appearance(), &[Density, Striped]),
                (tr::grid_gridlines(), &[RowLines, ColumnLines]),
            ],
            Self::Values => vec![
                (tr::grid_font(), &[GridFont, GridSize]),
                (tr::grid_values(), &[Nulls, Booleans, Preview]),
            ],
            Self::Formats => vec![
                (tr::grid_numbers(), &[Decimal, Thousands]),
                (tr::grid_temporal(), &[Dates, Times, Zone]),
            ],
            Self::Behavior => vec![
                (tr::grid_sort(), &[Order]),
                (tr::grid_editing(), &[ReadOnly, Enter, Wrap]),
            ],
        }
    }
    pub fn matches(self, query: &str) -> bool {
        query.is_empty()
            || self
                .groups()
                .into_iter()
                .any(|(name, fields)| fields.iter().any(|f| f.matches(self, name, query)))
    }
    pub fn reset(self, prefs: &mut Preferences) {
        let base = Preferences::default();
        let grid = &mut prefs.grid;
        match self {
            Self::General => {
                prefs.language = base.language;
                prefs.show_saved_connections = base.show_saved_connections;
                prefs.history_size = base.history_size;
            }
            Self::Appearance => {
                prefs.light = base.light;
                prefs.motion = base.motion;
                prefs.translucent = base.translucent;
                prefs.editor_translucent = base.editor_translucent;
                prefs.translucency = base.translucency;
                prefs.blur = base.blur;
            }
            Self::Editor => {
                prefs.font_size = base.font_size;
                prefs.auto_suggest = base.auto_suggest;
                prefs.syntax_check = base.syntax_check;
                prefs.uppercase = base.uppercase;
                prefs.indent = base.indent;
            }
            Self::Layout => {
                prefs.page_size = base.page_size;
                prefs.compact = base.compact;
                grid.pager_bottom = base.grid.pager_bottom;
                grid.striped = base.grid.striped;
                grid.row_lines = base.grid.row_lines;
                grid.column_lines = base.grid.column_lines;
            }
            Self::Values => {
                grid.monospace = base.grid.monospace;
                grid.font_size = base.grid.font_size;
                grid.nulls = base.grid.nulls;
                grid.booleans = base.grid.booleans;
                grid.preview_chars = base.grid.preview_chars;
            }
            Self::Formats => {
                grid.decimal_comma = base.grid.decimal_comma;
                grid.grouping = base.grid.grouping;
                grid.date = base.grid.date;
                grid.twelve_hour = base.grid.twelve_hour;
                grid.zone = base.grid.zone;
            }
            Self::Behavior => {
                grid.primary_desc = base.grid.primary_desc;
                grid.read_only = base.grid.read_only;
                grid.enter = base.grid.enter;
                grid.tab_wrap = base.grid.tab_wrap;
            }
        }
    }
}

impl Field {
    pub fn title(self) -> &'static str {
        use Field::*;
        match self {
            Locale => tr::language(),
            SavedConnections => tr::show_saved_connections(),
            Theme => tr::theme(),
            Motion => tr::style_motion(),
            Panels => tr::style_panels(),
            SqlBackground => tr::style_sql(),
            Blur => tr::style_blur(),
            Translucency => tr::style_intensity(),
            History => tr::runs_kept(),
            EditorFont => tr::font_size(),
            Suggest => tr::auto_suggestions(),
            Diagnostics => tr::local_validation(),
            Keywords => tr::format_uppercase(),
            Indent => tr::format_spaces(),
            PageSize => tr::page_default(),
            Position => tr::grid_pager(),
            Density => tr::row_density(),
            Striped => tr::grid_striped(),
            RowLines => tr::grid_row_lines(),
            ColumnLines => tr::grid_column_lines(),
            GridFont => tr::grid_font(),
            GridSize => tr::grid_font_size(),
            Nulls => tr::grid_null_label(),
            Booleans => tr::grid_boolean_label(),
            Preview => tr::grid_preview_chars(),
            Decimal => tr::grid_decimal(),
            Thousands => tr::grid_grouping(),
            Dates => tr::grid_dates(),
            Times => tr::grid_time(),
            Zone => tr::grid_zone(),
            Order => tr::grid_order(),
            ReadOnly => tr::grid_read_only(),
            Enter => tr::grid_enter(),
            Wrap => tr::grid_wrap(),
        }
    }
    pub fn note(self) -> Option<&'static str> {
        use Field::*;
        Some(match self {
            Theme => tr::grid_theme_note(),
            SavedConnections => tr::show_saved_connections_note(),
            Motion => tr::style_motion_note(),
            History => tr::runs_note(),
            PageSize => tr::page_new_query(),
            Preview => tr::grid_preview_note(),
            Zone => tr::grid_zone_note(),
            Order => tr::grid_order_note(),
            ReadOnly => tr::grid_read_only_note(),
            Enter => tr::grid_enter_note(),
            _ => return None,
        })
    }

    /// Keep familiar search terms useful after switching the UI language.
    fn aliases(self) -> &'static str {
        use Field::*;
        match self {
            Locale => "language english русский английский язык",
            SavedConnections => {
                "profiles startup database tree профили запуск подключения дерево объектов"
            }
            Theme => "theme dark light тёмная темная светлая тема",
            Motion => {
                "animations motion effects transitions dialogs menus анимации движение эффекты переходы окна меню плавность"
            }
            Panels => "панели прозрачность transparent translucent panels",
            SqlBackground => "редактор прозрачность sql editor transparency background",
            Blur => "размытие размывать фон blur acrylic backdrop",
            Translucency => "прозрачность интенсивность эффект opacity intensity transparency",
            History => "history sql console история запросы консоль",
            EditorFont | GridSize => "font size шрифт размер",
            Suggest => "suggest completion подсказки автодополнение",
            Diagnostics => "diagnostics syntax errors ошибки синтаксис",
            Keywords => "uppercase sql format ключевые слова регистр формат",
            Indent => "indentation spaces отступ пробелы",
            PageSize => "limit page size rows лимит размер страницы строк",
            Position => "pagination pager top bottom положение пагинация сверху снизу",
            Density => "density compact высота плотность компактно",
            Striped => "alternate stripe zebra полосы зебра",
            RowLines => "horizontal grid lines горизонтальные линии",
            ColumnLines => "vertical grid lines вертикальные линии",
            GridFont => "font family monospace шрифт моноширинный",
            Nulls => "null empty пустые значения",
            Booleans => "boolean true false да нет логические",
            Preview => "characters length preview длина предпросмотр",
            Decimal => "decimal separator point digits запятая точка десятичный",
            Thousands => "thousands grouping separator group пробел разделитель группы",
            Dates => "date calendar дата календарь",
            Times => "time clock am pm время часы",
            Zone => "time zone timestamp utc local часовой пояс смещение",
            Order => "primary key sorting asc desc order by pk сортировка ключ порядок",
            ReadOnly => "read only readonly edit changes только чтение изменение редактирование",
            Enter => "enter return next cell row ввод переход",
            Wrap => "tab shift wrap переход",
        }
    }
    pub fn matches(self, tab: Tab, group: &str, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let parent = if tab.is_grid() {
            format!(
                "{} {} grid table results",
                tr::grid_data(),
                tr::grid_settings()
            )
        } else {
            String::new()
        };
        let corpus = format!(
            "{} {} {group} {} {}",
            parent,
            tab.title(),
            self.title(),
            self.aliases()
        )
        .to_lowercase();
        query.split_whitespace().all(|word| corpus.contains(word))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_combines_localized_names_with_common_terms() {
        assert!(Tab::Layout.matches("page size"));
        assert!(Tab::Behavior.matches("primary key"));
        assert!(Tab::Formats.matches("utc"));
        assert!(Tab::Values.matches("логические"));
        assert!(Tab::General.matches("профили"));
        assert!(Tab::General.matches("profiles startup"));
        assert!(!Tab::General.matches("null"));
        assert!(!Tab::ALL.into_iter().any(|tab| tab.matches("zzz-unknown")));
    }
    #[test]
    fn reset_changes_only_the_chosen_group() {
        let mut p = Preferences {
            page_size: 444,
            show_saved_connections: true,
            compact: true,
            light: true,
            ..Default::default()
        };
        p.grid.pager_bottom = true;
        p.grid.read_only = true;
        Tab::Layout.reset(&mut p);
        assert_eq!(p.page_size, dbhero_engine::LIMIT);
        assert!(!p.compact && !p.grid.pager_bottom);
        assert!(p.light && p.grid.read_only);
        assert!(p.show_saved_connections);
        Tab::General.reset(&mut p);
        assert!(!p.show_saved_connections);
    }
}
