# aos-app architecture

Alterion Open Sheets is two crates and a launcher:

- `aos-core` holds the workbook, the formula engine, number formats, undo
  and file input and output. It has no GUI.
- `aos-app` is the gpui window around it.

```text
AppState (state.rs, one Entity)       the Book, the selection, the cell being
  |                                    edited, view settings, account, updates
  |  every write goes through Edit::edit, which notifies
  v
Workspace (workspace.rs, key context "Workspace")
  +- ribbon::TitleBar      quick access buttons, title, window buttons
  +- ribbon::Ribbon        File, Home, Insert, Formulas, Data, View, Help
  +- formulabar::FormulaBar   name box, fx, bar input
  +- grid::Grid            canvas painter + overlay cell input (key context "Grid")
  +- sheettabs::SheetTabs  add, rename, delete, drag to reorder
  +- status bar            mode, Average / Count / Sum, zoom
  +- overlays: backstage, contextmenu, dialogs, welcome
```

## Editing a cell

There are two text inputs: `Shared.cell_input`, drawn over the cell, and
`Shared.bar_input`, in the formula bar. `editing.rs` keeps the two in step.
Whichever one has the focus is the source of truth.

When the text is at a place where a reference can go, a click or an arrow key
inserts a reference instead of moving the selection. `editing::can_point`
decides when this point mode is on. The grid then draws the formula's
references as coloured boxes.

Enter, Tab and the arrows commit the edit through `AppState::commit`, which
calls `Book::set_input`. They then move the selection the way Excel does.

## Painting

`grid.rs` paints only what is visible. It walks the column and row axes from
the scroll position: `Axis::index_at` and `Axis::offset` are logarithmic, so
a sheet of a million rows costs the same as a small one. It then reads the
cells in that window with `Book::view`.

The geometry of each frame is kept in a `Frame`. Mouse handling uses it for
hit testing, so a click lands on what was drawn rather than on something
worked out again.

## Commands

`keymap::Action` lists every shortcut. `workspace::run_action` carries each
one out. The ribbon, the context menus and the keyboard all call
`run_action`, so the same command does the same thing from every route.

## Files

- `state.rs` decides the file format from the file extension.
- `aos_core::open` and `aos_core::save` read and write the file.
- `recovery.rs` takes xlsx snapshots on a timer.
- `handoff.rs` passes a file that was double clicked to the window that is
  already open.

## Work package hooks

The Excel parity work packages (`docs/EXCEL-PARITY.md`, "P0 handoff") each
live in their own files and plug in through fixed hook points: ribbon slots
(`ribbon::Slot`), context menu rows (`contextmenu::MENU_HOOKS`), grid layers
(`grid::paint_layers`, the mouse hooks, `Book::decoration` for per-cell
looks), dialogs registered in `dialogs::PANELS`, keymap actions gated by
each package's `READY`, and their own state in `AppState::features`. Every
workbook edit from the interface goes through `AppState::apply`, which makes
one undo step of whatever it does.
