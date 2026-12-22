# Raja

**A fast, keyboard-friendly file manager for Linux — written in Rust.**

Raja is a GTK4 + libadwaita file manager inspired by Caja, Nemo and
Nautilus, with a clean Caja-like interface: navigation sidebar with
expandable trees, tabs, multiple view modes, drag & drop, removable and
encrypted device support, bookmarks, search, image previews and full
keyboard navigation. Available in English, Portuguese and Spanish.

- **Author:** Alex Pereira Silva
- **Website:** <https://github.com/alexpseletr>
- **License:** GPL-3.0-only

---

## Features

### Navigation & browsing

- **Tabbed browsing** — multiple folders open at once (`Ctrl+T`, `Ctrl+W`,
  reorderable tabs).
- **Expandable sidebar trees** — a *Personal* tree rooted at your home
  folder (lazy-loaded subfolders), a *Locations* tree covering Home,
  the whole filesystem, mounted volumes and block devices, plus
  collapsible *Bookmarks*, *Devices* and *Filesystem* sections.
- **Location bar** — breadcrumb buttons navigate on click; the pencil
  button toggles an editable field where typing a path and pressing
  `Enter` navigates (non-path text runs a search, `Esc` cancels).
- **History** — back/forward (`Alt+Left` / `Alt+Right`) and up
  (`Alt+Up`).
- **Type-to-select** — just start typing to jump to a matching file.

### Views

- **Icons**, **Compact** and **List** views (`Ctrl+1` / `Ctrl+2` / `Ctrl+3`),
  plus a dedicated **Devices** view (`Ctrl+4`).
- Sort by name, size, date or type; ascending/descending; optional
  folders-first ordering.
- Configurable icon size and automatic or fixed column count.
- Rubber-band (lasso) selection in the grid views.
- **Two panes** (`F3`) — a second `GtkNotebook` with its own independent
  tabs opens beside the first (duplicating its folders); every pane has
  its own tabs, history, selection and view mode. The pane you last
  clicked receives the sidebar, shortcuts and clipboard actions, and a
  draggable divider resizes the split. Dragging files between panes
  asks whether to copy or move.

### Files & operations

- Open, open in new tab, open terminal here, **Open With…** (choose any
  installed application), rename (**inline**, Thunar style), copy, cut,
  paste, properties.
- Delete to Trash (`Delete`) or permanent delete with confirmation
  (`Shift+Delete`); the context menu follows the *permanent delete*
  preference.
- Create files and folders.
- Drag & drop inside the app and from/to other applications.
- Trash viewer with "Empty Trash".

### Devices & network

- Detects mounted volumes, removable media and unmounted devices in the
  sidebar and Devices view.
- Mount, unlock (encrypted devices via `udisks`/`cryptsetup` prompts),
  eject and safe-remove.
- "Connect to server" — browse remote folders over **SFTP/SSH**.

### Previews & search

- Hover an image to see a floating preview on the opposite side of the
  item (no layout flicker).
- Recursive search with a floating search bar (`Ctrl+F`).

### Personalization

- Preferences window: view mode defaults, icon size, columns, sorting,
  hidden files, single-click open, permanent delete, image previews,
  sidebar sections, theme (light/dark) and language.
- Fully translated UI — **English, Português, Español** — selectable in
  preferences or via `RAJA_LANG` (falls back to the system locale, then
  English).

---

## Screenshots

### Main window

![Main window](docs/screenshots/main-window.png)

### Sidebar navigation

![Sidebar navigation](docs/screenshots/sidebar-navigation.png)

### Location bar

![Location bar](docs/screenshots/location-bar.png)

### Views (list, compact and icons)

![List view](docs/screenshots/list-view.png)
![Compact view](docs/screenshots/compact-view.png)

### English UI

![English UI](docs/screenshots/english-ui.png)

## Requirements

- Linux with **GTK 4.10+** and **libadwaita 1.5+**
- Rust toolchain (`rustc`/`cargo`, edition 2021)
- For device mounting/eject: `udisks2` (usually present on desktop distros)

## Building from source

```bash
git clone https://github.com/alexpseletr/raja.git
cd raja
cargo build --release
./target/release/raja
```

### System dependencies

| Distro      | Packages                                        |
| ----------- | ----------------------------------------------- |
| Arch        | `gtk4 libadwaita`                               |
| Debian/Ubuntu| `libgtk-4-dev libadwaita-1-dev`                |
| Fedora      | `gtk4-devel libadwaita-devel`                   |
| openSUSE    | `gtk4-devel libadwaita-devel`                   |

## Running

```bash
cargo run            # debug build
./raja               # release binary copied to the repo root
./target/release/raja
```

## Configuration

Settings are stored in `~/.config/raja/config.json` (created on first
run). The app always starts in your home directory. If you used the app's previous name, `~/.config/remo/config.json`
is migrated automatically.

Environment variables:

- `RAJA_LANG` — force the UI language (`en`, `pt`, `es`).
- `REMO_LANG` — legacy alias, still honored.
- Otherwise the language is auto-detected from `LC_ALL`, `LC_MESSAGES`,
  `LANG` and `LANGUAGE`, falling back to English.

## Keyboard shortcuts

| Shortcut          | Action                              |
| ----------------- | ----------------------------------- |
| `Ctrl+T`          | New tab                             |
| `Ctrl+W`          | Close tab                           |
| `F3`              | Toggle second pane (notebook)      |
| `Alt+Left/Right`  | Back / forward                      |
| `Alt+Up`          | Up one level                        |
| `Ctrl+L`          | Edit location/path                  |
| `Ctrl+F`          | Search                              |
| `Ctrl+D`          | Add bookmark                        |
| `Ctrl+R` / `F5`   | Refresh                             |
| `F2`              | Rename (inline)                     |
| `Delete`          | Move to Trash                       |
| `Shift+Delete`    | Delete permanently                  |
| `Ctrl+N`          | New folder                          |
| `Ctrl+Shift+N`    | New file                            |
| `Ctrl+C` / `X` / `V` | Copy / cut / paste               |
| `Ctrl+A`          | Select all                          |
| `Ctrl+1/2/3/4`    | Icons / Compact / List / Devices    |
| `Ctrl` + scroll / `Ctrl` `+` `-` `0` | Icon zoom in/out/reset |
| `Ctrl+H`          | Toggle hidden files                 |
| `Ctrl+B`          | Toggle sidebar                      |
| `Ctrl+,`          | Preferences                         |
| `Enter`           | Open                                |

## Project structure

```
src/
├── main.rs       GTK application entry point, CSS, app registration
├── window.rs     Main window: toolbar, sidebar, menus, tabs, shortcuts
├── tab.rs        Per-tab state: views, sorting, search, drag & drop,
│                 devices view, preview, inline rename
├── model.rs      Directory listing, file metadata, file operations
├── devices.rs    Block-device discovery, mount/unlock/eject/safe-remove
├── config.rs     Persisted preferences (~/.config/raja/config.json)
└── i18n.rs       Language detection and string lookup
i18n/             Translation tables (en.json, pt.json, es.json)
docs/             GitHub Pages documentation (this file's website)
```

### Architecture notes

- **GTK4 + libadwaita**, single binary, no runtime downloads — all icons
  come from the system icon theme.
- The window owns up to two `Pane`s (left/right `GtkNotebook`s); each
  pane holds independent `Tab` objects with shared per-tab state
  (`Shared`: current directory, history, entries, clipboard, search
  state, pane index). All actions resolve the pane that was last
  clicked.
- File views use `GtkGridView` (icons/compact) and `GtkListBox` (list);
  the Devices view is a separate `ListBox`.
- Sidebar trees use `GtkTreeStore`/`GtkTreeView` with lazy child loading.
- All blocking I/O (directory listing, device probing) is kept off the
  UI path where practical; device operations shell out to
  `udisksctl`/`gio`.

## Adding a language

1. Copy `i18n/en.json` to `i18n/<code>.json`.
2. Translate the values (keys stay in English).
3. Register the language in `src/i18n.rs` (`LANGUAGES`).
4. Missing keys automatically fall back to English.

## Contributing

Issues and pull requests are welcome on
<https://github.com/alexpseletr/raja>. Please keep the code style
consistent (`cargo fmt`), run `cargo test` (unit tests cover the model,
config, i18n and device-classification logic), and test on a real GTK4
desktop session.

## Documentation site

A bilingual (English/Português) documentation page is in `docs/index.html`
and can be published with GitHub Pages (Settings → Pages → `/docs`).

## License

This project is licensed under the **GNU General Public License v3.0**
(see [LICENSE](LICENSE)).
