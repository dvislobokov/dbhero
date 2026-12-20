//! Command palette: a searchable list of workspace commands.
use dbhero_ui::{Palette, bold, col, dialog_frame, glyph, panel_tint, row};
use gpui::{prelude::*, *};
use gpui_component::Sizable;
use gpui_component::input::{Input, InputEvent, InputState};

#[derive(Clone)]
pub struct Command {
    pub id: SharedString,
    pub title: SharedString,
    pub hint: SharedString,
    pub icon: &'static str,
    pub keywords: SharedString,
}

impl Command {
    pub fn new(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        icon: &'static str,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            hint: SharedString::default(),
            icon,
            keywords: SharedString::default(),
        }
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn keywords(mut self, keywords: impl Into<SharedString>) -> Self {
        self.keywords = keywords.into();
        self
    }
}

/// Rank commands for a query. Every whitespace-separated term must appear in
/// the title or keywords; title matches rank above keyword matches, and a
/// title that starts with a term ranks above one that merely contains it.
pub fn filter(commands: &[Command], query: &str) -> Vec<usize> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|term| term.to_lowercase())
        .collect();
    if terms.is_empty() {
        return (0..commands.len()).collect();
    }
    let mut ranked: Vec<(usize, usize)> = Vec::new();
    for (index, command) in commands.iter().enumerate() {
        let title = command.title.to_lowercase();
        let keywords = command.keywords.to_lowercase();
        let mut score = 0usize;
        let mut matched = true;
        for term in &terms {
            if title.starts_with(term.as_str()) {
                score += 0;
            } else if title.contains(term.as_str()) {
                score += 1;
            } else if keywords.contains(term.as_str()) {
                score += 3;
            } else {
                matched = false;
                break;
            }
        }
        if matched {
            ranked.push((score, index));
        }
    }
    ranked.sort_by_key(|&(score, index)| (score, index));
    ranked.into_iter().map(|(_, index)| index).collect()
}

pub enum Event {
    Run(SharedString),
    Dismiss,
}
impl EventEmitter<Event> for PaletteView {}

pub struct PaletteView {
    input: Entity<InputState>,
    empty: SharedString,
    commands: Vec<Command>,
    matches: Vec<usize>,
    selected: usize,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl PaletteView {
    pub fn new(
        placeholder: impl Into<SharedString>,
        empty: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder: SharedString = placeholder.into();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder.to_string()));
        cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _, event: &InputEvent, w, cx| match event {
                InputEvent::Change => {
                    this.refilter(cx);
                }
                InputEvent::PressEnter { .. } => {
                    this.run_selected(w, cx);
                }
                _ => {}
            },
        )
        .detach();
        let focus = cx.focus_handle();
        Self {
            input,
            empty: empty.into(),
            commands: Vec::new(),
            matches: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            focus,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn set_commands(&mut self, commands: Vec<Command>, cx: &mut Context<Self>) {
        self.commands = commands;
        self.refilter(cx);
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.matches = filter(&self.commands, &query);
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    /// Handle navigation keys captured before the input sees them.
    pub fn key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        match key {
            "escape" => {
                cx.emit(Event::Dismiss);
                true
            }
            "up" if !self.matches.is_empty() => {
                self.selected = if self.selected == 0 {
                    self.matches.len() - 1
                } else {
                    self.selected - 1
                };
                self.scroll.scroll_to_item(self.selected);
                cx.notify();
                true
            }
            "down" if !self.matches.is_empty() => {
                self.selected = (self.selected + 1) % self.matches.len();
                self.scroll.scroll_to_item(self.selected);
                cx.notify();
                true
            }
            _ => false,
        }
    }

    fn run_selected(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(&index) = self.matches.get(self.selected) {
            cx.emit(Event::Run(self.commands[index].id.clone()));
        }
    }

    fn run(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(command) = self.commands.get(index) {
            cx.emit(Event::Run(command.id.clone()));
        }
    }

    pub fn panel(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(dbhero_ui::SurfacePrefs::current(cx).light);
        let mut list = col()
            .id("palette-list")
            .max_h(px(360.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .py_1();
        for (rank, &index) in self.matches.iter().enumerate() {
            let command = &self.commands[index];
            let selected = rank == self.selected;
            let title = command.title.clone();
            let hint = command.hint.clone();
            let icon = command.icon;
            list = list.child(
                row()
                    .id(("palette-item", index))
                    .h(px(32.))
                    .mx_1()
                    .px_2()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.selected))
                    .when(!selected, |d| d.hover(|s| s.bg(p.hover)))
                    .child(glyph(icon).text_color(if selected { p.blue } else { p.muted }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(selected, |d| d.text_color(p.blue))
                            .child(title),
                    )
                    .when(!hint.is_empty(), |d| {
                        d.child(div().text_xs().text_color(p.muted).child(hint))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.run(index, cx))),
            );
        }
        let body = if self.matches.is_empty() {
            div()
                .px_3()
                .py_6()
                .text_color(p.muted)
                .child(self.empty.clone())
                .into_any_element()
        } else {
            list.into_any_element()
        };
        dialog_frame(p)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                let key = e.keystroke.key.as_str();
                if matches!(key, "escape" | "up" | "down")
                    && !e.keystroke.modifiers.modified()
                    && this.key(key, cx)
                {
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .w(px(560.))
            .max_w_full()
            .max_h_full()
            .bg(panel_tint(p.panel, cx))
            .child(
                row()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.line)
                    .child(glyph("search").text_color(p.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.input).small()),
                    ),
            )
            .child(body)
            .child(
                row()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .border_t_1()
                    .border_color(p.line)
                    .text_xs()
                    .text_color(p.muted)
                    .child(bold("↑↓"))
                    .child("Enter")
                    .child("Esc"),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, filter};

    fn commands() -> Vec<Command> {
        vec![
            Command::new("new-console", "New console", "plus").keywords("query tab"),
            Command::new("connections", "Connections", "db"),
            Command::new("theme", "Toggle theme", "sun"),
            Command::new("settings", "Settings", "settings"),
            Command::new("save", "Save script", "save"),
            Command::new("save-as", "Save script as…", "save"),
            Command::new("query-builder", "Query builder", "diagram").keywords("select visual"),
        ]
    }

    fn ids(query: &str) -> Vec<&'static str> {
        let list = commands();
        filter(&list, query)
            .into_iter()
            .map(|i| match i {
                0 => "new-console",
                1 => "connections",
                2 => "theme",
                3 => "settings",
                4 => "save",
                5 => "save-as",
                _ => "query-builder",
            })
            .collect()
    }

    #[test]
    fn empty_query_keeps_every_command_in_order() {
        assert_eq!(
            ids(""),
            [
                "new-console",
                "connections",
                "theme",
                "settings",
                "save",
                "save-as",
                "query-builder"
            ]
        );
        assert_eq!(ids("   ").len(), 7);
    }

    #[test]
    fn search_is_case_insensitive_and_ranks_prefix_first() {
        assert_eq!(ids("SAVE"), ["save", "save-as"]);
        assert_eq!(ids("theme"), ["theme"]);
    }

    #[test]
    fn every_term_must_match_and_keywords_are_searched() {
        assert_eq!(ids("save script"), ["save", "save-as"]);
        assert_eq!(ids("save as"), ["save-as"]);
        assert_eq!(ids("visual"), ["query-builder"]);
        assert_eq!(ids("tab new"), ["new-console"]);
        assert!(ids("nonexistent").is_empty());
        assert!(ids("save theme").is_empty());
    }
}
