---
name: ui-crate-feature
description: Add or change UI in dbhero-grid, dbhero-editor or dbhero-palette using the host-trait pattern, wire it in src/editor_glue.rs or src/grid_glue.rs, and cover it with tests. Use when working on the result grid, SQL editor, command palette or their host traits.
---

# Changing a UI crate

`crates/dbhero-grid`, `crates/dbhero-editor` and `crates/dbhero-palette` hold UI features, but they cannot see the application. The app (`src/`) supplies state through host traits.

## Pattern

1. **Find the owning crate**
   - grid rendering, columns, paging, row editing, JSON editor, export menu, plan panel → `crates/dbhero-grid/src/`
   - completion, definition, signature help, drafts, syntax checks, formatting → `crates/dbhero-editor/src/`
   - command palette widget and `Command` type → `crates/dbhero-palette/src/lib.rs`; the commands themselves are listed in `src/commands.rs`
2. **Extend a host trait, not the app** — root traits live in `crates/dbhero-editor/src/host.rs` (`EditorHost`, `EditorDoc`, `EditorConsole`, `EditorOptions`) and `crates/dbhero-grid/src/host.rs` (`GridHost`, `GridDoc`, `GridPrefs`). Submodules define capability traits (`TableHost`, `EditingHost`, `ExportMenuHost`, `CompletionHost`, `ToolsHost`, ...) with blanket impls:
   ```rust
   impl<V: GridHost> TableHost for V {}
   ```
   Add the workspace methods your feature needs to the root trait, with a default when that makes sense.
3. **Implement in the glue** — update `impl GridHost for Workspace` / `impl GridDoc for Document` in `src/grid_glue.rs`, or `impl EditorHost for Workspace` / `impl EditorDoc for Document` / `impl EditorConsole for Console` in `src/editor_glue.rs`. Delegate to existing `Workspace` methods where they exist.
4. **Visibility** — anything used by another crate, the app or app tests must be `pub` (or `pub(crate)` inside the crate): types, enums, functions and modules such as `pub mod editing;`.
5. **Imports** — `src/main.rs` imports the crates' public items and host traits; app submodules and test modules start with `use super::*;`. Crates use `dbhero_engine::...`, `dbhero_sql::...`, `dbhero_editor::...`; the old `crate::results::`, `crate::db::`, `crate::ui::`, `crate::editor::` paths no longer exist.
6. **Strings** — user-visible text goes through `dbhero_core::i18n` (`use dbhero_core::i18n as tr;`) and is added in both English and Russian.
7. **Preferences** — read settings through `Preferences::current(cx)` in the glue (see `GridHost::prefs`) instead of reaching into the app's settings from the crate.

## Tests

- Pure logic gets `#[cfg(test)] mod tests` next to it.
- GPUI widget tests use `#[gpui::test]` with `TestAppContext` or `VisualTestContext`. The app's grid and editor UI tests live in `src/grid_glue/ui_tests.rs` and `src/grid_glue/tabs_ui_tests.rs`, and a module must be declared under `#[cfg(all(test, feature = "ui-tests"))]`:
  ```sh
  cargo test --locked --bin db-hero --features ui-tests
  ```
- Crate tests that need engine fixtures use `dbhero-engine = { ..., features = ["test-support"] }` in `[dev-dependencies]`.

## Verify

Format only the workspace packages, then run the crate tests and the app UI tests (skill `build-and-test`). If the change is visible, run the app (`cargo run --locked`) and try it in the SQLite demo database.
