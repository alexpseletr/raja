use crate::config::{self, Config, SortKey, ViewMode};
use crate::devices::{self, DeviceKind};
use crate::i18n;
use crate::model;
use crate::tab::Tab;
use libadwaita as adw;
use gio::prelude::*;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// One side of the split view: a notebook with its own independent tabs.
struct Pane {
    index: usize,
    notebook: gtk4::Notebook,
    tabs: RefCell<Vec<Rc<Tab>>>,
}

impl Pane {
    fn new(index: usize) -> Rc<Self> {
        let notebook = gtk4::Notebook::new();
        notebook.set_scrollable(true);
        notebook.set_show_tabs(true);
        notebook.set_hexpand(true);
        notebook.set_vexpand(true);
        Rc::new(Self {
            index,
            notebook,
            tabs: RefCell::new(Vec::new()),
        })
    }

    fn active_tab(&self) -> Option<Rc<Tab>> {
        let idx = self.notebook.current_page()? as usize;
        self.tabs.borrow().get(idx).cloned()
    }
}

pub struct FmWindow {
    pub window: gtk4::ApplicationWindow,
    config: Rc<RefCell<Config>>,
    clipboard: Rc<RefCell<Option<(Vec<PathBuf>, bool)>>>,
    left: Rc<Pane>,
    right: RefCell<Option<Rc<Pane>>>,
    /// True when the right-hand pane is the target of actions/navigation.
    active_pane: Cell<bool>,
    /// Horizontal paned holding the two notebooks side by side.
    content_paned: gtk4::Paned,
    /// Pane index (0/1) a drag started in, used to ask copy-or-move on
    /// cross-pane drops.
    pub(crate) drag_source_pane: Cell<Option<usize>>,

    path_entry: gtk4::Entry,
    location_edit_btn: gtk4::Button,
    crumb_box: gtk4::Box,
    crumb_scroll: gtk4::ScrolledWindow,
    back_btn: gtk4::Button,
    fwd_btn: gtk4::Button,
    up_btn: gtk4::Button,
    refresh_btn: gtk4::Button,
    new_folder_btn: gtk4::Button,
    new_tab_btn: gtk4::Button,
    bookmark_btn: gtk4::Button,
    view_btn: gtk4::Button,
    search_btn: gtk4::Button,

    home_tree_store: gtk4::TreeStore,
    home_tree_view: gtk4::TreeView,
    bookmarks_box: gtk4::ListBox,
    fs_box: gtk4::ListBox,
    devices_box: gtk4::ListBox,
    tree_view: gtk4::TreeView,
    tree_store: gtk4::TreeStore,

    paned: gtk4::Paned,
    toast_overlay: adw::ToastOverlay,
    shortcut_controller: gtk4::ShortcutController,
    /// True while the sidebar selection is being synced programmatically, so
    /// row-selected handlers don't trigger navigations in a loop.
    sidebar_sync: Cell<bool>,
    /// Sidebar sections: (id, header button, arrow icon, content widget).
    sidebar_sections: Vec<(String, gtk4::Button, gtk4::Image, gtk4::Widget)>,
}

fn icon_btn(icon_name: &str, tooltip: &str) -> gtk4::Button {
    let btn = gtk4::Button::from_icon_name(icon_name);
    btn.set_tooltip_text(Some(tooltip));
    btn.add_css_class("flat");
    btn
}

/// Caja-style toolbar button: icon + text label.
fn tool_btn(icon_name: &str, label: &str) -> gtk4::Button {
    let btn = gtk4::Button::new();
    let box_ = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let img = gtk4::Image::from_icon_name(icon_name);
    img.set_pixel_size(18);
    img.set_valign(gtk4::Align::Center);
    let lbl = gtk4::Label::new(Some(label));
    lbl.set_valign(gtk4::Align::Center);
    box_.append(&img);
    box_.append(&lbl);
    btn.set_child(Some(&box_));
    btn.set_tooltip_text(Some(label));
    btn
}

fn caption(text: &str) -> gtk4::Label {
    let l = gtk4::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_margin_top(12);
    l.set_margin_bottom(4);
    l.set_margin_start(12);
    l.add_css_class("caption");
    l.add_css_class("dim-label");
    l
}

/// Collapsible sidebar section header: arrow + title, toggles `content`.
fn section_header(title: &str) -> (gtk4::Button, gtk4::Image) {
    let btn = gtk4::Button::new();
    btn.add_css_class("flat");
    let box_ = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    box_.set_margin_start(8);
    box_.set_margin_top(10);
    box_.set_margin_bottom(2);
    let arrow = gtk4::Image::from_icon_name("go-down");
    arrow.set_pixel_size(12);
    arrow.set_valign(gtk4::Align::Center);
    let lbl = gtk4::Label::new(Some(title));
    lbl.add_css_class("caption");
    lbl.add_css_class("dim-label");
    box_.append(&arrow);
    box_.append(&lbl);
    btn.set_child(Some(&box_));
    (btn, arrow)
}

fn wire_section(btn: &gtk4::Button, arrow: &gtk4::Image, content: &gtk4::Widget) {
    let content = content.clone();
    let arrow = arrow.clone();
    btn.connect_clicked(move |_| {
        let visible = !content.is_visible();
        content.set_visible(visible);
        arrow.set_icon_name(Some(if visible {
            "go-down"
        } else {
            "go-next"
        }));
    });
}

impl FmWindow {
    pub fn build(app: &gtk4::Application) -> Rc<Self> {
        let config = Rc::new(RefCell::new(config::load()));
        let clipboard = Rc::new(RefCell::new(None));

        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title(&i18n::t("app.name"))
            .default_width(1150)
            .default_height(720)
            .build();
        window.set_icon_name(Some("system-file-manager"));
        Self::apply_theme(&config.borrow().theme);

        let toast_overlay = adw::ToastOverlay::new();
        window.set_child(Some(&toast_overlay));

        // ---------- menu bar (Caja style) ----------
        let menu_model = Self::build_menu_model();
        let menu_bar = gtk4::PopoverMenuBar::from_model(Some(&menu_model));
        menu_bar.add_css_class("raja-menubar");

        // ---------- toolbar ----------
        let toolbar = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        toolbar.set_margin_start(4);
        toolbar.set_margin_end(4);
        toolbar.set_margin_top(3);
        toolbar.set_margin_bottom(3);

        let back_btn = tool_btn("go-previous", &i18n::t("action.back"));
        let fwd_btn = tool_btn("go-next", &i18n::t("action.forward"));
        let up_btn = tool_btn("go-up", &i18n::t("action.up"));
        let refresh_btn = icon_btn("view-refresh", &i18n::t("action.refresh"));
        let new_folder_btn = tool_btn("folder-new", &i18n::t("action.new_folder"));
        let new_tab_btn = tool_btn("tab-new", &i18n::t("action.new_tab"));
        let bookmark_btn = tool_btn("bookmark-new", &i18n::t("action.add_bookmark"));
        let search_btn = tool_btn("system-search", &i18n::t("action.search"));
        let view_btn = tool_btn("view-grid-symbolic", &i18n::t("action.view_icons"));

        // Location bar: breadcrumb buttons for quick navigation; the entry
        // appears on demand (Ctrl+L or click on empty crumb space) and also
        // accepts search text.
        let crumb_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .hexpand(true)
            .build();
        let crumb_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        crumb_box.set_hexpand(false);
        crumb_scroll.set_child(Some(&crumb_box));

        let path_entry = gtk4::Entry::builder()
            .placeholder_text("/")
            .hexpand(true)
            .build();
        path_entry.add_css_class("raja-location");
        path_entry.set_visible(false);

        // Pencil button toggles breadcrumb <-> editable location mode.
        let location_edit_btn = gtk4::Button::from_icon_name("document-edit-symbolic");
        location_edit_btn.add_css_class("flat");
        location_edit_btn.set_tooltip_text(Some(&i18n::t("action.edit_location")));

        let location_wrap = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        location_wrap.set_hexpand(true);
        location_wrap.set_margin_start(18);
        location_wrap.set_margin_end(10);
        location_wrap.append(&location_edit_btn);
        location_wrap.append(&crumb_scroll);
        location_wrap.append(&path_entry);

        toolbar.append(&back_btn);
        toolbar.append(&fwd_btn);
        toolbar.append(&up_btn);
        toolbar.append(&refresh_btn);
        toolbar.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
        toolbar.append(&location_wrap);
        toolbar.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
        toolbar.append(&new_folder_btn);
        toolbar.append(&new_tab_btn);
        toolbar.append(&bookmark_btn);
        toolbar.append(&search_btn);
        toolbar.append(&view_btn);

        // ---------- sidebar ----------
        let bookmarks_box = Self::new_sidebar_list();
        let fs_box = Self::new_sidebar_list();
        let devices_box = Self::new_sidebar_list();

        // Home tree: expandable directory tree rooted at the personal folder.
        let home_tree_store = gtk4::TreeStore::new(&[
            String::static_type(), // name
            String::static_type(), // path
            String::static_type(), // has children ("1"/"0")
            String::static_type(), // unused
            String::static_type(), // icon name
        ]);
        let home_tree_view = gtk4::TreeView::with_model(&home_tree_store);
        let home_name_col = gtk4::TreeViewColumn::new();
        let home_icon_cell = gtk4::CellRendererPixbuf::new();
        home_icon_cell.set_property("icon-size", gtk4::IconSize::Normal);
        home_name_col.pack_start(&home_icon_cell, false);
        home_name_col.add_attribute(&home_icon_cell, "icon-name", 4);
        let home_name_cell = gtk4::CellRendererText::new();
        home_name_cell.set_property("width-chars", 26);
        home_name_cell.set_property("ellipsize", gtk4::pango::EllipsizeMode::End);
        home_name_col.pack_start(&home_name_cell, true);
        home_name_col.add_attribute(&home_name_cell, "text", 0);
        home_tree_view.append_column(&home_name_col);
        home_tree_view.set_headers_visible(false);
        home_tree_view.set_show_expanders(true);
        home_tree_view.set_enable_search(false);
        let home_tree_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(&home_tree_view)
            .build();
        home_tree_scroll.set_size_request(-1, 190);

        let tree_store = gtk4::TreeStore::new(&[
            String::static_type(), // name
            String::static_type(), // path
            String::static_type(), // has children ("1"/"0")
            String::static_type(), // block device (empty for folders)
            String::static_type(), // icon name
        ]);
        let tree_view = gtk4::TreeView::with_model(&tree_store);
        let name_col = gtk4::TreeViewColumn::new();
        let icon_cell = gtk4::CellRendererPixbuf::new();
        icon_cell.set_property("icon-size", gtk4::IconSize::Normal);
        name_col.pack_start(&icon_cell, false);
        name_col.add_attribute(&icon_cell, "icon-name", 4);
        let name_cell = gtk4::CellRendererText::new();
        name_cell.set_property("width-chars", 26);
        name_cell.set_property("ellipsize", gtk4::pango::EllipsizeMode::End);
        name_col.pack_start(&name_cell, true);
        name_col.add_attribute(&name_cell, "text", 0);
        tree_view.append_column(&name_col);
        tree_view.set_headers_visible(false);
        tree_view.set_show_expanders(true);
        tree_view.set_enable_search(false);

        let sidebar_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let mut sections: Vec<(String, gtk4::Button, gtk4::Image, gtk4::Widget)> = Vec::new();

        // The outer sidebar_scrolled handles scrolling for the whole sidebar;
        // sections are collapsible via their headers.
        let (h, a) = section_header(&i18n::t("sidebar.personal"));
        wire_section(&h, &a, home_tree_scroll.upcast_ref());
        sections.push((
            "personal".into(),
            h.clone(),
            a.clone(),
            home_tree_scroll.clone().upcast(),
        ));
        sidebar_box.append(&h);
        sidebar_box.append(&home_tree_scroll);

        let (h, a) = section_header(&i18n::t("sidebar.bookmarks"));
        wire_section(&h, &a, bookmarks_box.upcast_ref());
        sections.push((
            "bookmarks".into(),
            h.clone(),
            a.clone(),
            bookmarks_box.clone().upcast(),
        ));
        sidebar_box.append(&h);
        sidebar_box.append(&bookmarks_box);

        let (h, a) = section_header(&i18n::t("sidebar.filesystem"));
        wire_section(&h, &a, fs_box.upcast_ref());
        sections.push((
            "filesystem".into(),
            h.clone(),
            a.clone(),
            fs_box.clone().upcast(),
        ));
        sidebar_box.append(&h);
        sidebar_box.append(&fs_box);

        let (h, a) = section_header(&i18n::t("sidebar.devices"));
        wire_section(&h, &a, devices_box.upcast_ref());
        sections.push((
            "devices".into(),
            h.clone(),
            a.clone(),
            devices_box.clone().upcast(),
        ));
        sidebar_box.append(&h);
        sidebar_box.append(&devices_box);

        let (h, a) = section_header(&i18n::t("sidebar.locations"));
        sidebar_box.append(&h);

        let tree_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(&tree_view)
            .build();
        tree_scroll.set_size_request(-1, 260);
        wire_section(&h, &a, tree_scroll.upcast_ref());
        sections.push((
            "locations".into(),
            h.clone(),
            a.clone(),
            tree_scroll.clone().upcast(),
        ));
        sidebar_box.append(&tree_scroll);

        let sidebar_scrolled = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .max_content_width(300)
            .child(&sidebar_box)
            .build();
        sidebar_scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        sidebar_scrolled.set_size_request(230, -1);

        // ---------- panes (notebooks) ----------
        let left = Pane::new(0);
        let content_paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        content_paned.set_start_child(Some(&left.notebook));
        content_paned.set_resize_start_child(true);
        content_paned.set_shrink_start_child(true);

        // ---------- assemble ----------
        let content_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        content_box.append(&menu_bar);
        content_box.append(&toolbar);

        let paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        paned.set_start_child(Some(&sidebar_scrolled));
        paned.set_end_child(Some(&content_paned));
        paned.set_resize_start_child(true);
        paned.set_shrink_start_child(true);
        paned.set_position(config.borrow().sidebar_width.clamp(150, 420));
        paned.set_wide_handle(true);
        content_box.append(&paned);

        toast_overlay.set_child(Some(&content_box));

        let shortcut_controller = gtk4::ShortcutController::new();
        shortcut_controller.set_scope(gtk4::ShortcutScope::Managed);

        let win = Rc::new(Self {
            window,
            config,
            clipboard,
            left,
            right: RefCell::new(None),
            active_pane: Cell::new(false),
            content_paned,
            drag_source_pane: Cell::new(None),
            path_entry,
            location_edit_btn,
            crumb_box,
            crumb_scroll,
            back_btn,
            fwd_btn,
            up_btn,
            refresh_btn,
            new_folder_btn,
            new_tab_btn,
            bookmark_btn,
            view_btn,
            search_btn,
            home_tree_store,
            home_tree_view,
            bookmarks_box,
            fs_box,
            devices_box,
            tree_view,
            tree_store,
            paned,
            toast_overlay,
            shortcut_controller,
            sidebar_sync: Cell::new(false),
            sidebar_sections: sections,
        });

        win.populate_personal();
        win.populate_bookmarks();
        win.populate_filesystem();
        win.populate_devices();
        win.populate_tree_roots();
        win.setup_signals();
        win.setup_sidebar_drops();
        win.setup_actions();
        win.setup_context_menus();

        // Always start in the home directory.
        let start = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        win.create_tab(start);

        if win.config.borrow().maximized {
            win.window.maximize();
        }

        win
    }

    fn new_sidebar_list() -> gtk4::ListBox {
        let list = gtk4::ListBox::new();
        list.add_css_class("navigation-sidebar");
        list.set_selection_mode(gtk4::SelectionMode::Single);
        list
    }

    // ================= panes & tabs =================

    /// The pane that currently receives actions (last clicked).
    pub(crate) fn active_pane(&self) -> Rc<Pane> {
        if self.active_pane.get() {
            if let Some(r) = self.right.borrow().clone() {
                return r;
            }
        }
        self.left.clone()
    }

    fn pane_by_index(&self, idx: usize) -> Option<Rc<Pane>> {
        if idx == 0 {
            Some(self.left.clone())
        } else {
            self.right.borrow().clone()
        }
    }

    /// Every tab in both panes (used by global preference changes).
    fn all_tabs(&self) -> Vec<Rc<Tab>> {
        let mut out: Vec<Rc<Tab>> = self.left.tabs.borrow().clone();
        if let Some(r) = self.right.borrow().clone() {
            out.extend(r.tabs.borrow().iter().cloned());
        }
        out
    }

    fn create_tab_in_pane(self: &Rc<Self>, pane: &Rc<Pane>, path: PathBuf) -> Rc<Tab> {
        let tab = Tab::build(
            Rc::downgrade(self),
            self.config.clone(),
            self.clipboard.clone(),
            pane.index,
        );
        let idx = pane.tabs.borrow().len() as u32;
        pane.notebook.append_page(&tab.root, Some(&tab.tab_label));
        pane.notebook.set_tab_reorderable(&tab.root, true);
        pane.tabs.borrow_mut().push(tab.clone());
        pane.notebook.set_current_page(Some(idx));
        tab.navigate_initial(path);
        self.on_tab_changed();
        tab
    }

    /// New tab in the pane with the given index (0 = left, 1 = right).
    pub(crate) fn create_tab_in(self: &Rc<Self>, pane_idx: usize, path: PathBuf) -> Rc<Tab> {
        let pane = self
            .pane_by_index(pane_idx)
            .unwrap_or_else(|| self.left.clone());
        self.create_tab_in_pane(&pane, path)
    }

    /// New tab in whichever pane is currently active.
    pub(crate) fn create_tab(self: &Rc<Self>, path: PathBuf) -> Rc<Tab> {
        let pane = self.active_pane();
        self.create_tab_in_pane(&pane, path)
    }

    pub(crate) fn open_path(self: &Rc<Self>, path: PathBuf) {
        let start = if path.is_dir() {
            path
        } else {
            path.parent()
                .filter(|p| p.is_dir())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")))
        };
        self.create_tab(start);
    }

    pub(crate) fn active_tab(&self) -> Option<Rc<Tab>> {
        self.active_pane().active_tab()
    }

    fn with_tab<F: FnOnce(&Rc<Tab>)>(&self, f: F) {
        if let Some(tab) = self.active_tab() {
            f(&tab);
        }
    }

    pub(crate) fn on_tab_changed(self: &Rc<Self>) {
        self.update_toolbar();
        if let Some(tab) = self.active_tab() {
            let dir = tab.current_dir();
            self.update_sidebar_selection(&dir);
        }
    }

    pub(crate) fn close_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        let pane = self
            .left
            .tabs
            .borrow()
            .iter()
            .any(|t| Rc::ptr_eq(t, tab))
            .then(|| self.left.clone())
            .or_else(|| {
                self.right
                    .borrow()
                    .clone()
                    .filter(|p| p.tabs.borrow().iter().any(|t| Rc::ptr_eq(t, tab)))
            });
        let Some(pane) = pane else { return };
        let idx = pane.tabs.borrow().iter().position(|t| Rc::ptr_eq(t, tab));
        let Some(idx) = idx else { return };
        pane.notebook.remove_page(Some(idx as u32));
        pane.tabs.borrow_mut().remove(idx);
        self.on_tab_changed();
        if pane.tabs.borrow().is_empty() {
            if pane.index == 0 {
                let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
                self.create_tab_in_pane(&self.left.clone(), home);
            } else {
                // Closing the last tab of the right pane closes the pane.
                self.content_paned.set_end_child(None::<&gtk4::Widget>);
                *self.right.borrow_mut() = None;
                self.active_pane.set(false);
            }
        }
    }

    fn close_current_tab(self: &Rc<Self>) {
        if let Some(tab) = self.active_tab() {
            self.close_tab(&tab);
        }
    }

    fn close_other_tabs(self: &Rc<Self>) {
        let pane = self.active_pane();
        let Some(keep) = pane.active_tab() else { return };
        let mut i = 0;
        while i < pane.tabs.borrow().len() {
            let remove = {
                let tabs = pane.tabs.borrow();
                !Rc::ptr_eq(&tabs[i], &keep)
            };
            if remove {
                pane.notebook.remove_page(Some(i as u32));
                pane.tabs.borrow_mut().remove(i);
            } else {
                i += 1;
            }
        }
        self.on_tab_changed();
    }

    /// F3: toggle the second pane — a full independent notebook that
    /// starts as a copy of the left pane's tabs (same folders).
    pub(crate) fn toggle_split_view(self: &Rc<Self>) {
        if self.right.borrow().is_some() {
            self.content_paned.set_end_child(None::<&gtk4::Widget>);
            *self.right.borrow_mut() = None;
            self.active_pane.set(false);
            self.on_tab_changed();
            return;
        }
        let pane = Pane::new(1);
        // Duplicate the left pane's tabs: same directories, fully
        // independent state afterwards.
        let dirs: Vec<PathBuf> = self
            .left
            .tabs
            .borrow()
            .iter()
            .map(|t| t.current_dir())
            .collect();
        let dirs = if dirs.is_empty() {
            vec![dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))]
        } else {
            dirs
        };
        *self.right.borrow_mut() = Some(pane.clone());
        self.content_paned.set_end_child(Some(&pane.notebook));
        for d in dirs {
            self.create_tab_in_pane(&pane, d);
        }
        // 50/50 split once the widget is allocated.
        let cp = self.content_paned.clone();
        glib::idle_add_local_once(move || {
            let w = cp.width();
            if w > 0 {
                cp.set_position(w / 2);
            }
        });
        self.wire_pane(&pane, true);
        self.active_pane.set(true);
        self.on_tab_changed();
    }

    /// Click tracking + tab-change refresh for a pane's notebook.
    fn wire_pane(self: &Rc<Self>, pane: &Rc<Pane>, is_right: bool) {
        {
            let this = Rc::downgrade(self);
            let nb = pane.notebook.clone();
            nb.connect_switch_page(move |_, _, _| {
                if let Some(t) = this.upgrade() {
                    t.on_tab_changed();
                }
            });
        }
        {
            // Any click inside this pane's tabs makes it the action target.
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(1);
            let this = Rc::downgrade(self);
            gesture.connect_pressed(move |_, _, _, _| {
                if let Some(t) = this.upgrade() {
                    t.active_pane.set(is_right);
                }
            });
            pane.notebook.add_controller(gesture);
        }
    }

    fn update_toolbar(self: &Rc<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let (pos, len) = tab.history_state();
        self.back_btn.set_sensitive(pos > 0);
        self.fwd_btn.set_sensitive(pos + 1 < len);
        let cur = tab.current_dir();
        self.up_btn
            .set_sensitive(cur.parent().map(|p| p != cur.as_path()).unwrap_or(false));

        let display = if tab.search_active() {
            format!("{} — {}", cur.display(), tab.search_query())
        } else {
            cur.display().to_string()
        };
        self.path_entry.set_text(&display);
        self.rebuild_crumbs(&cur);

        let icon = match tab.view_mode() {
            ViewMode::Icons => "view-grid-symbolic",
            ViewMode::Compact => "view-grid-symbolic",
            ViewMode::List => "view-list-symbolic",
            ViewMode::Devices => "drive-harddisk",
        };
        self.view_btn.set_icon_name(icon);

        let name = cur
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "/".to_string());
        self.window
            .set_title(Some(format!("{} — {}", name, i18n::t("app.name")).as_str()));
    }

    // ================= location bar =================

    fn show_location_entry(self: &Rc<Self>) {
        self.crumb_scroll.set_visible(false);
        self.path_entry.set_visible(true);
        self.path_entry.grab_focus();
        self.path_entry.select_region(0, -1);
    }

    fn hide_location_entry(&self) {
        self.path_entry.set_visible(false);
        self.crumb_scroll.set_visible(true);
    }

    fn rebuild_crumbs(self: &Rc<Self>, path: &Path) {
        while let Some(c) = self.crumb_box.first_child() {
            self.crumb_box.remove(&c);
        }
        if !path.is_absolute() {
            return;
        }
        let sep = || {
            let l = gtk4::Label::new(Some("›"));
            l.add_css_class("dim-label");
            l.set_margin_start(2);
            l.set_margin_end(2);
            l.set_valign(gtk4::Align::Center);
            l
        };
        // Root button.
        {
            let b = gtk4::Button::from_icon_name("drive-harddisk");
            b.add_css_class("flat");
            b.set_tooltip_text(Some("/"));
            let this = Rc::clone(self);
            b.connect_clicked(move |_| this.with_tab(|t| t.navigate_to(PathBuf::from("/"), true)));
            self.crumb_box.append(&b);
        }
        let mut cur = PathBuf::from("/");
        for comp in path.components().skip(1) {
            cur.push(comp.as_os_str());
            self.crumb_box.append(&sep());
            let label = comp.as_os_str().to_string_lossy().to_string();
            let b = gtk4::Button::with_label(&label);
            b.add_css_class("flat");
            let p = cur.clone();
            let this = Rc::clone(self);
            b.connect_clicked(move |_| this.with_tab(|t| t.navigate_to(p.clone(), true)));
            self.crumb_box.append(&b);
        }
    }

    // ================= toolbar callbacks =================

    pub(crate) fn refresh_devices_sidebar(&self) {
        self.populate_devices();
        self.populate_tree_roots();
    }

    pub(crate) fn refresh_bookmarks(&self) {
        self.populate_bookmarks();
    }

    pub(crate) fn toast(&self, msg: &str) {
        let toast = adw::Toast::new(msg);
        toast.set_timeout(3);
        self.toast_overlay.add_toast(toast);
    }

    // ================= sidebar =================

    fn sidebar_row(
        icon_name: &str,
        label: &str,
        tip: &str,
        list: &gtk4::ListBox,
    ) -> gtk4::ListBoxRow {
        let box_ = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        box_.set_margin_start(10);
        box_.set_margin_end(8);
        box_.set_margin_top(5);
        box_.set_margin_bottom(5);
        let img = gtk4::Image::from_icon_name(icon_name);
        img.set_pixel_size(16);
        img.set_valign(gtk4::Align::Center);
        let lbl = gtk4::Label::new(Some(label));
        lbl.set_xalign(0.0);
        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        box_.append(&img);
        box_.append(&lbl);
        let row = gtk4::ListBoxRow::new();
        row.set_child(Some(&box_));
        row.set_tooltip_text(Some(tip));
        list.append(&row);
        row
    }

    fn clear_listbox(list: &gtk4::ListBox) {
        while let Some(row) = list.first_child() {
            list.remove(&row);
        }
    }

    fn populate_personal(&self) {
        self.home_tree_store.clear();
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let home_iter = self.home_tree_insert(
            None,
            &i18n::t("nav.home"),
            &home.to_string_lossy(),
            true,
            "user-home",
        );
        self.home_tree_load_children(&home_iter);
        let hp = self.home_tree_store.path(&home_iter);
        self.home_tree_view.expand_to_path(&hp);

        let trash = trash_files_dir();
        self.home_tree_insert(
            None,
            &i18n::t("nav.trash"),
            &trash.to_string_lossy(),
            true,
            "user-trash",
        );
        self.home_tree_insert(
            None,
            &i18n::t("nav.network"),
            "net:connect",
            false,
            "network-server",
        );
    }

    fn home_tree_insert(
        &self,
        parent: Option<&gtk4::TreeIter>,
        name: &str,
        path: &str,
        has_children: bool,
        icon: &str,
    ) -> gtk4::TreeIter {
        let has = if has_children { "1" } else { "0" };
        self.home_tree_store.insert_with_values(
            parent,
            None,
            &[
                (0, &name.to_value()),
                (1, &path.to_value()),
                (2, &has.to_value()),
                (3, &"".to_value()),
                (4, &icon.to_value()),
            ],
        )
    }

    fn home_tree_load_children(&self, iter: &gtk4::TreeIter) {
        if self.home_tree_store.get::<String>(iter, 2) != "1" {
            return;
        }
        if self.home_tree_store.iter_children(Some(iter)).is_some() {
            return;
        }
        let path = PathBuf::from(self.home_tree_store.get::<String>(iter, 1));
        let Ok(entries) = model::list_dir(&path, false) else {
            return;
        };
        let mut dirs: Vec<model::FileEntry> = entries.into_iter().filter(|e| e.is_dir).collect();
        dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        for d in dirs {
            let path_s = d.path.to_string_lossy().to_string();
            self.home_tree_insert(
                Some(iter),
                &d.name,
                &path_s,
                has_subdir(&d.path),
                "folder",
            );
        }
    }

    fn home_tree_selected_path(tv: &gtk4::TreeView) -> Option<String> {
        let sel = tv.selection();
        let (_m, iter) = sel.selected()?;
        let model = tv.model()?;
        let ts = model.downcast::<gtk4::TreeStore>().ok()?;
        Some(ts.get::<String>(&iter, 1))
    }

    fn activate_home_tree_path(self: &Rc<Self>, path: &str) {
        if path == "net:connect" {
            self.connect_to_server();
            return;
        }
        let p = PathBuf::from(path);
        if p.is_dir() {
            self.with_tab(|t| t.navigate_to(p.clone(), true));
        } else {
            self.toast(&i18n::t("error.no_such_dir"));
        }
    }

    fn populate_filesystem(&self) {
        Self::clear_listbox(&self.fs_box);
        let row = Self::sidebar_row(
            "drive-harddisk",
            &i18n::t("nav.filesystem"),
            "/",
            &self.fs_box,
        );
        row.set_widget_name("path:/");
    }

    fn populate_bookmarks(&self) {
        Self::clear_listbox(&self.bookmarks_box);
        let bookmarks = self.config.borrow().bookmarks.clone();
        for b in bookmarks {
            let p = PathBuf::from(&b);
            if p.exists() {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| b.clone());
                let row = Self::sidebar_row(
                    "user-bookmarks",
                    &name,
                    &p.to_string_lossy(),
                    &self.bookmarks_box,
                );
                row.set_widget_name(&format!("path:{}", p.display()));
            }
        }
    }

    fn device_icon(kind: &DeviceKind) -> &'static str {
        match kind {
            DeviceKind::Mounted { .. } => "drive-removable-media",
            DeviceKind::Mountable => "drive-removable-media",
            DeviceKind::Encrypted => "changes-prevent",
            DeviceKind::Unmounted => "drive-harddisk",
        }
    }

    fn populate_devices(&self) {
        Self::clear_listbox(&self.devices_box);
        for (i, dev) in devices::list_devices().iter().enumerate() {
            let icon = Self::device_icon(&dev.kind);
            let label = if dev.size.is_empty() {
                dev.name.clone()
            } else {
                format!("{} ({})", dev.name, dev.size)
            };
            let tip = match &dev.kind {
                DeviceKind::Mounted { path } => format!("{} — {}", dev.name, path.display()),
                DeviceKind::Mountable => format!("{} — {}", dev.name, i18n::t("action.mount")),
                DeviceKind::Encrypted => format!("{} — {}", dev.name, i18n::t("msg.locked")),
                DeviceKind::Unmounted => dev.name.clone(),
            };
            let row = Self::sidebar_row(icon, &label, &tip, &self.devices_box);
            row.set_widget_name(&format!("dev:{}", i));
        }
    }

    // ================= tree =================

    fn tree_insert(
        &self,
        parent: Option<&gtk4::TreeIter>,
        name: &str,
        path: &str,
        has_children: bool,
        block: &str,
        icon: &str,
    ) -> gtk4::TreeIter {
        let has = if has_children { "1" } else { "0" };
        self.tree_store.insert_with_values(
            parent,
            None,
            &[
                (0, &name.to_value()),
                (1, &path.to_value()),
                (2, &has.to_value()),
                (3, &block.to_value()),
                (4, &icon.to_value()),
            ],
        )
    }

    fn populate_tree_roots(&self) {
        self.tree_store.clear();
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));

        // Home — expanded by default.
        let home_iter = self.tree_insert(
            None,
            &i18n::t("nav.home"),
            &home.to_string_lossy(),
            true,
            "",
            "user-home",
        );
        self.tree_load_children(&home_iter);
        let hp = self.tree_store.path(&home_iter);
        self.tree_view.expand_to_path(&hp);

        // Whole filesystem — collapsed.
        self.tree_insert(None, &i18n::t("sidebar.filesystem"), "/", true, "", "drive-harddisk");

        // Mounted volumes and media directories — collapsed roots.
        let mut seen = std::collections::HashSet::new();
        for dev in devices::list_devices() {
            if let DeviceKind::Mounted { path } = &dev.kind {
                let s = path.to_string_lossy().to_string();
                if seen.insert(s.clone()) {
                    self.tree_insert(None, &dev.name, &s, true, "", "drive-removable-media");
                }
            }
        }
        let mut media_dirs: Vec<(String, PathBuf)> = Vec::new();
        for base in ["/media", "/mnt"] {
            if let Ok(rd) = std::fs::read_dir(base) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        media_dirs.push((e.file_name().to_string_lossy().to_string(), p));
                    }
                }
            }
        }
        // /run/media/<user>/<label>
        if let Ok(rd) = std::fs::read_dir("/run/media") {
            for user in rd.flatten() {
                if let Ok(rd2) = std::fs::read_dir(user.path()) {
                    for e in rd2.flatten() {
                        let p = e.path();
                        if p.is_dir() {
                            media_dirs.push((e.file_name().to_string_lossy().to_string(), p));
                        }
                    }
                }
            }
        }
        for (name, p) in media_dirs {
            let s = p.to_string_lossy().to_string();
            if seen.insert(s.clone()) {
                self.tree_insert(None, &name, &s, true, "", "drive-removable-media");
            }
        }

        // Devices root (block devices, for mount/unmount/eject).
        let dev_root = self.tree_insert(None, &i18n::t("sidebar.devices"), "", false, "", "drive-removable-media");
        for dev in devices::list_devices() {
            let path = match &dev.kind {
                DeviceKind::Mounted { path } => path.to_string_lossy().to_string(),
                _ => String::new(),
            };
            self.tree_insert(Some(&dev_root), &dev.name, &path, false, &dev.block_path, "drive-removable-media");
        }
    }

    fn tree_iter_path(&self, iter: &gtk4::TreeIter) -> String {
        self.tree_store.get::<String>(iter, 1)
    }

    fn tree_iter_block(&self, iter: &gtk4::TreeIter) -> String {
        self.tree_store.get::<String>(iter, 3)
    }

    fn tree_load_children(&self, iter: &gtk4::TreeIter) {
        if self.tree_store.get::<String>(iter, 2) != "1" {
            return;
        }
        if self.tree_store.iter_children(Some(iter)).is_some() {
            return;
        }
        let path = PathBuf::from(self.tree_iter_path(iter));
        let Ok(entries) = model::list_dir(&path, false) else {
            return;
        };
        let mut dirs: Vec<model::FileEntry> = entries.into_iter().filter(|e| e.is_dir).collect();
        dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        for d in dirs {
            let path_s = d.path.to_string_lossy().to_string();
            self.tree_insert(Some(iter), &d.name, &path_s, has_subdir(&d.path), "", "folder");
        }
    }

    fn tree_reveal(&self, target: &Path) {
        // Pick the top-level node with the longest matching path so that e.g.
        // the Home branch is used for home paths instead of "/".
        let mut best: Option<gtk4::TreeIter> = None;
        let mut best_len = 0usize;
        let mut it = self.tree_store.iter_children(None::<&gtk4::TreeIter>);
        while let Some(i) = it {
            let node_path = PathBuf::from(self.tree_iter_path(&i));
            let len = node_path.as_os_str().len();
            if len > best_len && !node_path.as_os_str().is_empty() && target.starts_with(&node_path)
            {
                best_len = len;
                best = Some(i.clone());
            }
            let mut ni = i.clone();
            it = if self.tree_store.iter_next(&mut ni) {
                Some(ni)
            } else {
                None
            };
        }
        let Some(root) = best else { return };
        let mut queue: Vec<gtk4::TreeIter> = vec![root];
        while let Some(iter) = queue.pop() {
            let node_path = PathBuf::from(self.tree_iter_path(&iter));
            if node_path.as_os_str().is_empty() || !target.starts_with(&node_path) {
                continue;
            }
            self.tree_load_children(&iter);
            let tp = self.tree_store.path(&iter);
            self.tree_view.expand_to_path(&tp);
            if let Some(col) = self.tree_view.columns().first() {
                <gtk4::TreeView as gtk4::prelude::TreeViewExt>::set_cursor(&self.tree_view, &tp, Some(col), false);
            }
            let mut child = self.tree_store.iter_children(Some(&iter));
            while let Some(c) = child {
                let cpath = PathBuf::from(self.tree_iter_path(&c));
                if !cpath.as_os_str().is_empty() && target.starts_with(&cpath) {
                    queue.push(c.clone());
                }
                let mut nc = c.clone();
                child = if self.tree_store.iter_next(&mut nc) {
                    Some(nc)
                } else {
                    None
                };
            }
        }
    }

    fn tree_selected_data(tv: &gtk4::TreeView) -> Option<(PathBuf, String)> {
        let sel = tv.selection();
        let (_m, iter) = sel.selected()?;
        let model = tv.model()?;
        let ts = model.downcast::<gtk4::TreeStore>().ok()?;
        let path: String = ts.get::<String>(&iter, 1);
        let block: String = ts.get::<String>(&iter, 3);
        Some((PathBuf::from(path), block))
    }

    fn update_sidebar_selection(&self, cur: &Path) {
        let cur_s = cur.to_string_lossy().to_string();
        self.sidebar_sync.set(true);
        for list in [&self.bookmarks_box, &self.fs_box] {
            let mut found = false;
            for row in Self::listbox_rows(list) {
                let name = row.widget_name().to_string();
                let tip = row
                    .tooltip_text()
                    .map(|g| g.to_string())
                    .unwrap_or_default();
                let row_path = name
                    .strip_prefix("path:")
                    .map(|s| s.to_string())
                    .unwrap_or(tip);
                if row_path == cur_s {
                    list.select_row(Some(&row));
                    found = true;
                    break;
                }
            }
            if !found {
                list.unselect_all();
            }
        }

        self.devices_box.unselect_all();
        for (i, dev) in devices::list_devices().iter().enumerate() {
            if let DeviceKind::Mounted { path } = &dev.kind {
                if *path == cur {
                    let name = format!("dev:{}", i);
                    for row in Self::listbox_rows(&self.devices_box) {
                        if row.widget_name() == name {
                            self.devices_box.select_row(Some(&row));
                            break;
                        }
                    }
                    break;
                }
            }
        }
        self.sidebar_sync.set(false);
        self.tree_reveal(cur);
    }

    fn listbox_rows(list: &gtk4::ListBox) -> Vec<gtk4::ListBoxRow> {
        let mut rows = Vec::new();
        let mut child = list.first_child();
        while let Some(w) = child {
            if let Some(row) = w.downcast_ref::<gtk4::ListBoxRow>().cloned() {
                rows.push(row);
            }
            child = w.next_sibling();
        }
        rows
    }

    // ================= signals =================

    fn setup_signals(self: &Rc<Self>) {
        // Type-to-select: printable keys jump to the matching file in the
        // active tab (skipped while an entry widget has focus).
        {
            let this = Rc::clone(self);
            let key = gtk4::EventControllerKey::new();
            key.connect_key_pressed(move |_, keyval, _, state| {
                if state.intersects(
                    gdk4::ModifierType::CONTROL_MASK
                        | gdk4::ModifierType::ALT_MASK
                        | gdk4::ModifierType::META_MASK
                        | gdk4::ModifierType::SUPER_MASK,
                ) {
                    return glib::Propagation::Proceed;
                }
                let Some(ch) = keyval.to_unicode() else {
                    return glib::Propagation::Proceed;
                };
                if !ch.is_alphanumeric() && ch != ' ' && ch != '-' && ch != '_' {
                    return glib::Propagation::Proceed;
                }
                if let Some(root) = this.window.root() {
                    if let Some(mut w) = root.focus() {
                        loop {
                            if w.is::<gtk4::Entry>() {
                                return glib::Propagation::Proceed;
                            }
                            match w.parent() {
                                Some(p) => w = p,
                                None => break,
                            }
                        }
                    }
                }
                let handled = this
                    .active_tab()
                    .map(|t| t.type_key(ch))
                    .unwrap_or(false);
                if handled {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            self.window.add_controller(key);
        }
        {
            let this = Rc::clone(&self);
            self.back_btn.connect_clicked(move |_| {
                this.with_tab(|t| t.navigate_history(false));
            });
        }
        {
            let this = Rc::clone(&self);
            self.fwd_btn.connect_clicked(move |_| {
                this.with_tab(|t| t.navigate_history(true));
            });
        }
        {
            let this = Rc::clone(&self);
            self.up_btn.connect_clicked(move |_| this.with_tab(|t| t.go_up()));
        }
        {
            let this = Rc::clone(&self);
            self.refresh_btn.connect_clicked(move |_| this.with_tab(|t| t.refresh()));
        }
        {
            let this = Rc::clone(&self);
            self.new_folder_btn
                .connect_clicked(move |_| this.with_tab(|t| t.new_folder()));
        }
        {
            let this = Rc::clone(&self);
            self.new_tab_btn.connect_clicked(move |_| {
                let path = this
                    .active_tab()
                    .map(|t| t.current_dir())
                    .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")));
                this.create_tab(path);
            });
        }
        {
            let this = Rc::clone(&self);
            self.bookmark_btn
                .connect_clicked(move |_| this.with_tab(|t| t.toggle_bookmark()));
        }
        {
            let this = Rc::clone(&self);
            self.search_btn
                .connect_clicked(move |_| this.with_tab(|t| t.start_search()));
        }
        {
            let this = Rc::clone(&self);
            self.view_btn
                .connect_clicked(move |_| this.with_tab(|t| t.toggle_view_mode()));
        }

        // Pencil button toggles between breadcrumb and editable mode.
        {
            let this = Rc::clone(&self);
            self.location_edit_btn.connect_clicked(move |btn| {
                if gtk4::prelude::WidgetExt::is_visible(&this.path_entry) {
                    this.hide_location_entry();
                } else {
                    this.show_location_entry();
                }
                let _ = btn;
            });
        }

        // Location entry: accepts paths or search text.
        {
            let this = Rc::clone(&self);
            self.path_entry.connect_activate(move |entry| {
                let text = entry.text().to_string();
                if text.is_empty() {
                    return;
                }
                let mut p = text.trim().to_string();
                if p.starts_with("~/") {
                    if let Some(home) = dirs::home_dir() {
                        p = format!("{}{}", home.display(), &p[1..]);
                    }
                }
                if p.starts_with('/') {
                    this.with_tab(|t| t.navigate_to(PathBuf::from(&p), true));
                } else {
                    this.with_tab(|t| t.search_for(p.clone()));
                }
                this.hide_location_entry();
            });
        }
        // Escape leaves edit mode without navigating.
        {
            let this = Rc::clone(&self);
            let keys = gtk4::EventControllerKey::new();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gtk4::gdk::Key::Escape {
                    this.hide_location_entry();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            self.path_entry.add_controller(keys);
        }

        // Click on empty breadcrumb space switches to the editable entry.
        {
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(1);
            let this = Rc::clone(&self);
            gesture.connect_pressed(move |_g, _, x, y| {
                if let Some(mut w) = this.crumb_scroll.pick(x, y, gtk4::PickFlags::DEFAULT) {
                    // The pick returns the deepest widget (often a label
                    // inside the button) — walk up to detect real buttons.
                    loop {
                        if w.is::<gtk4::Button>() {
                            return;
                        }
                        match w.parent() {
                            Some(p) => w = p,
                            None => break,
                        }
                    }
                }
                this.show_location_entry();
            });
            self.crumb_scroll.add_controller(gesture);
        }

        // Sidebar path lists (personal, bookmarks, filesystem).
        for list in [&self.bookmarks_box, &self.fs_box] {
            let this = Rc::clone(&self);
            list.connect_row_selected(move |_, row| {
                if this.sidebar_sync.get() {
                    return;
                }
                let Some(row) = row else { return };
                if row.widget_name().starts_with("net:") {
                    this.connect_to_server();
                    return;
                }
                let name = row.widget_name().to_string();
                let tip = row
                    .tooltip_text()
                    .map(|g| g.to_string())
                    .unwrap_or_default();
                let path_str = name
                    .strip_prefix("path:")
                    .map(|s| s.to_string())
                    .unwrap_or(tip);
                if path_str.is_empty() {
                    return;
                }
                let p = PathBuf::from(path_str);
                if p.is_dir() {
                    this.with_tab(|t| t.navigate_to(p.clone(), true));
                } else {
                    this.toast(&i18n::t("error.no_such_dir"));
                }
            });
        }

        // Sidebar devices: single click opens/mounts/unlocks.
        {
            let this = Rc::clone(&self);
            self.devices_box.connect_row_selected(move |_, row| {
                if this.sidebar_sync.get() {
                    return;
                }
                let Some(row) = row else { return };
                let name = row.widget_name().to_string();
                let Some(idx_s) = name.strip_prefix("dev:") else { return };
                let Ok(i) = idx_s.parse::<usize>() else { return };
                let Some(dev) = devices::list_devices().get(i).cloned() else {
                    return;
                };
                match &dev.kind {
                    DeviceKind::Mounted { path } => {
                        let p = path.clone();
                        this.with_tab(|t| t.navigate_to(p.clone(), true));
                    }
                    _ => {
                        let block = dev.block_path.clone();
                        this.with_tab(|t| t.activate_device_by_block(&block));
                    }
                }
            });
        }

        // Tree: expand / activate.
        {
            let this = Rc::clone(&self);
            self.tree_view.connect_row_expanded(move |_, iter, _| {
                this.tree_load_children(&iter);
            });
        }
        {
            let this = Rc::clone(&self);
            self.tree_view.connect_row_activated(move |tv, _p, _c| {
                if let Some((path, block)) = Self::tree_selected_data(tv) {
                    this.with_tab(|t| {
                        if block.is_empty() {
                            t.navigate_to(path.clone(), true);
                        } else {
                            t.activate_device_by_block(&block);
                        }
                    });
                }
            });
        }

        // Tree: single click navigates (like Caja).
        {
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(1);
            let this = Rc::downgrade(&self);
            gesture.connect_pressed(move |_g, n_press, x, y| {
                if n_press != 1 {
                    return;
                }
                let Some(this) = this.upgrade() else { return };
                let Some((Some(tree_path), _col, _, _)) =
                    this.tree_view.path_at_pos(x as i32, y as i32)
                else {
                    return;
                };
                let Some(iter) = this.tree_store.iter(&tree_path) else { return };
                if let Some(col) = this.tree_view.columns().first() {
                    <gtk4::TreeView as gtk4::prelude::TreeViewExt>::set_cursor(
                        &this.tree_view,
                        &tree_path,
                        Some(col),
                        false,
                    );
                }
                let block = this.tree_iter_block(&iter);
                let node = PathBuf::from(this.tree_iter_path(&iter));
                this.with_tab(|t| {
                    if block.is_empty() {
                        if !node.as_os_str().is_empty() {
                            t.navigate_to(node.clone(), true);
                        }
                    } else {
                        t.activate_device_by_block(&block);
                    }
                });
            });
            self.tree_view.add_controller(gesture);
        }

        // Home tree (sidebar "Pasta pessoal"): expand / navigate.
        {
            let this = Rc::clone(&self);
            self.home_tree_view.connect_row_expanded(move |_, iter, _| {
                this.home_tree_load_children(&iter);
            });
        }
        {
            let this = Rc::clone(&self);
            self.home_tree_view.connect_row_activated(move |tv, _p, _c| {
                if let Some(path) = Self::home_tree_selected_path(tv) {
                    this.activate_home_tree_path(&path);
                }
            });
        }
        {
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(1);
            let this = Rc::downgrade(&self);
            gesture.connect_pressed(move |_g, n_press, x, y| {
                if n_press != 1 {
                    return;
                }
                let Some(this) = this.upgrade() else { return };
                let Some((Some(tp), _col, _, _)) =
                    this.home_tree_view.path_at_pos(x as i32, y as i32)
                else {
                    return;
                };
                let Some(iter) = this.home_tree_store.iter(&tp) else { return };
                if let Some(col) = this.home_tree_view.columns().first() {
                    <gtk4::TreeView as gtk4::prelude::TreeViewExt>::set_cursor(
                        &this.home_tree_view,
                        &tp,
                        Some(col),
                        false,
                    );
                }
                let path: String = this.home_tree_store.get::<String>(&iter, 1);
                this.activate_home_tree_path(&path);
            });
            self.home_tree_view.add_controller(gesture);
        }
        {
            // Right-click on the home tree: same folder menu as the
            // locations tree.
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(3);
            let this = Rc::downgrade(&self);
            gesture.connect_pressed(move |_g, n_press, x, y| {
                if n_press != 1 {
                    return;
                }
                let Some(this) = this.upgrade() else { return };
                let Some((Some(tp), _col, _, _)) =
                    this.home_tree_view.path_at_pos(x as i32, y as i32)
                else {
                    return;
                };
                let Some(iter) = this.home_tree_store.iter(&tp) else { return };
                let node_s: String = this.home_tree_store.get::<String>(&iter, 1);
                if node_s == "net:connect" {
                    return;
                }
                if let Some(col) = this.home_tree_view.columns().first() {
                    <gtk4::TreeView as gtk4::prelude::TreeViewExt>::set_cursor(
                        &this.home_tree_view,
                        &tp,
                        Some(col),
                        false,
                    );
                }
                let node = PathBuf::from(node_s);
                if node.as_os_str().is_empty() || !node.is_dir() {
                    return;
                }
                this.show_path_menu(&this.home_tree_view, &node, x, y);
            });
            self.home_tree_view.add_controller(gesture);
        }

        // Notebook page switch.
        {
            let this = Rc::clone(&self);
            let left = self.left.clone();
            this.wire_pane(&left, false);
        }

        // Paned width: do not persist while maximized (GTK grows the pane) and
        // restore the saved width when the window leaves the maximized state.
        {
            let this = Rc::clone(&self);
            self.paned.connect_position_notify(move |p| {
                let pos = p.position();
                if pos > 50 && !this.window.is_maximized() {
                    this.config.borrow_mut().sidebar_width = pos.clamp(150, 420);
                    this.save_config_quiet();
                }
            });
        }
        {
            let this = Rc::clone(&self);
            self.window
                .connect_notify_local(Some("is-maximized"), move |w, _| {
                    if !w.is_maximized() {
                        let pos = this.config.borrow().sidebar_width.clamp(150, 420);
                        this.paned.set_position(pos);
                    }
                });
        }

        // Window close.
        {
            let this = Rc::clone(&self);
            self.window.connect_close_request(move |_| {
                this.save_config_quiet();
                glib::Propagation::Proceed
            });
        }
    }

    fn save_config_quiet(&self) {
        let mut cfg = self.config.borrow().clone();
        if let Some(tab) = self.active_tab() {
            cfg.last_path = tab.current_dir().to_string_lossy().to_string();
        }
        cfg.maximized = self.window.is_maximized();
        let _ = config::save(&cfg);
    }

    // ================= actions & shortcuts =================

    fn add_shortcut(&self, accel: &str, action_name: &str) {
        let Some(trigger) = gtk4::ShortcutTrigger::parse_string(accel) else {
            return;
        };
        let named = gtk4::NamedAction::new(action_name);
        let shortcut = gtk4::Shortcut::new(Some(trigger), Some(named));
        self.shortcut_controller.add_shortcut(shortcut);
    }

    fn setup_actions(self: &Rc<Self>) {
        let group = gio::SimpleActionGroup::new();
        macro_rules! act {
            ($name:literal, $f:expr) => {{
                let name: &'static str = $name;
                let f = $f;
                let weak = Rc::downgrade(self);
                let action = gio::SimpleAction::new(name, None);
                action.connect_activate(move |_, _| {
                    if let Some(this) = weak.upgrade() {
                        f(&this);
                    }
                });
                group.add_action(&action);
            }};
        }
        macro_rules! tab_act {
            ($name:literal, $method:ident) => {
                act!($name, |w: &Rc<Self>| w.with_tab(|t| t.$method()));
            };
        }

        act!("back", |w: &Rc<Self>| w.with_tab(|t| t.navigate_history(false)));
        act!("forward", |w: &Rc<Self>| w.with_tab(|t| t.navigate_history(true)));
        act!("up", |w: &Rc<Self>| w.with_tab(|t| t.go_up()));
        tab_act!("refresh", refresh);
        tab_act!("new-folder", new_folder);
        tab_act!("new-file", new_file);
        tab_act!("rename", rename_selected);
        tab_act!("trash", trash_selected);
        tab_act!("delete-permanent", permanent_delete_selected);
        act!("copy", |w: &Rc<Self>| w.with_tab(|t| t.copy_selected(false)));
        act!("cut", |w: &Rc<Self>| w.with_tab(|t| t.copy_selected(true)));
        tab_act!("paste", paste);
        tab_act!("properties", properties);
        tab_act!("bookmark", toggle_bookmark);
        tab_act!("open", open_selected);
        tab_act!("open-with", open_with);
        tab_act!("select-all", select_all);
        act!("view-icons", |w: &Rc<Self>| w.with_tab(|t| t.set_view_mode(ViewMode::Icons)));
        act!("view-compact", |w: &Rc<Self>| w.with_tab(|t| t.set_view_mode(ViewMode::Compact)));
        act!("view-list", |w: &Rc<Self>| w.with_tab(|t| t.set_view_mode(ViewMode::List)));
        act!("view-devices", |w: &Rc<Self>| w.with_tab(|t| t.set_view_mode(ViewMode::Devices)));
        tab_act!("toggle-hidden", toggle_hidden);
        tab_act!("toggle-preview", toggle_preview);
        tab_act!("search", start_search);
        act!("split", |w: &Rc<Self>| w.toggle_split_view());
        act!("zoom-in", |w: &Rc<Self>| w.with_tab(|t| t.zoom_by(8)));
        act!("zoom-out", |w: &Rc<Self>| w.with_tab(|t| t.zoom_by(-8)));
        act!("zoom-reset", |w: &Rc<Self>| w.with_tab(|t| t.zoom_reset()));
        tab_act!("empty-trash", empty_trash);
        act!("preferences", |w: &Rc<Self>| w.show_preferences());
        act!("about", |w: &Rc<Self>| w.show_about());
        {
            // Stateful so the View menu can show a checkmark.
            let act = gio::SimpleAction::new_stateful(
                "toggle-sidebar",
                None,
                &true.to_variant(),
            );
            let weak = Rc::downgrade(self);
            act.connect_activate(move |a, _| {
                let Some(this) = weak.upgrade() else { return };
                this.toggle_sidebar();
                let visible = this.paned.position() > 50;
                a.set_state(&visible.to_variant());
            });
            group.add_action(&act);
        }

        // Per-section show/hide actions for the sidebar.
        for (suffix, _h, _a, _c) in self.sidebar_sections.clone() {
            let act = gio::SimpleAction::new_stateful(
                &format!("section-{}", suffix),
                None,
                &true.to_variant(),
            );
            let weak = Rc::downgrade(self);
            let suffix2 = suffix.clone();
            act.connect_activate(move |a, _| {
                let Some(this) = weak.upgrade() else { return };
                if let Some((_, h, arrow, c)) = this
                    .sidebar_sections
                    .iter()
                    .find(|(s, _, _, _)| *s == suffix2)
                {
                    let v = !h.is_visible();
                    h.set_visible(v);
                    c.set_visible(v);
                    arrow.set_icon_name(Some(if v {
                        "go-down"
                    } else {
                        "go-next"
                    }));
                    a.set_state(&v.to_variant());
                }
            });
            group.add_action(&act);
        }
        act!("new-tab", |w: &Rc<Self>| {
            let path = w
                .active_tab()
                .map(|t| t.current_dir())
                .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")));
            w.create_tab(path);
        });
        act!("open-new-tab", |w: &Rc<Self>| w.with_tab(|t| t.open_in_new_tab()));
        act!("open-terminal", |w: &Rc<Self>| w.with_tab(|t| t.open_terminal()));
        act!("eject-path", |w: &Rc<Self>| {
            w.with_tab(|t| {
                if let Some(p) = t.selected_ejectable_path() {
                    t.eject_path(p);
                }
            });
        });
        {
            let weak = Rc::downgrade(self);
            let action = gio::SimpleAction::new("copy-path", None);
            action.connect_activate(move |_, _| {
                let Some(this) = weak.upgrade() else { return };
                this.with_tab(|t| {
                    let paths = t.selected_paths();
                    if paths.is_empty() {
                        return;
                    }
                    let s = paths
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if let Some(d) = gdk4::Display::default() {
                        d.clipboard().set_text(&s);
                        this.toast(&i18n::t("msg.path_copied"));
                    }
                });
            });
            group.add_action(&action);
        }
        act!("close-tab", |w: &Rc<Self>| w.close_current_tab());
        act!("close-other-tabs", |w: &Rc<Self>| w.close_other_tabs());
        act!("location", |w: &Rc<Self>| w.show_location_entry());

        self.window.insert_action_group("win", Some(&group));
        self.window.add_controller(self.shortcut_controller.clone());

        self.add_shortcut("<Alt>Left", "win.back");
        self.add_shortcut("<Alt>Right", "win.forward");
        self.add_shortcut("<Alt>Up", "win.up");
        self.add_shortcut("<Control>l", "win.location");
        self.add_shortcut("<Control>f", "win.search");
        self.add_shortcut("<Control>d", "win.bookmark");
        self.add_shortcut("<Control>r", "win.refresh");
        self.add_shortcut("<F5>", "win.refresh");
        self.add_shortcut("F2", "win.rename");
        self.add_shortcut("F3", "win.split");
        self.add_shortcut("<Control>equal", "win.zoom-in");
        self.add_shortcut("<Control>shift+equal", "win.zoom-in");
        self.add_shortcut("<Control>KP_Add", "win.zoom-in");
        self.add_shortcut("<Control>minus", "win.zoom-out");
        self.add_shortcut("<Control>KP_Subtract", "win.zoom-out");
        self.add_shortcut("<Control>0", "win.zoom-reset");
        self.add_shortcut("Delete", "win.trash");
        self.add_shortcut("<Shift>Delete", "win.delete-permanent");
        self.add_shortcut("<Control>n", "win.new-folder");
        self.add_shortcut("<Control><Shift>n", "win.new-file");
        self.add_shortcut("<Control>c", "win.copy");
        self.add_shortcut("<Control>x", "win.cut");
        self.add_shortcut("<Control>v", "win.paste");
        self.add_shortcut("<Control>a", "win.select-all");
        self.add_shortcut("<Control>1", "win.view-icons");
        self.add_shortcut("<Control>2", "win.view-compact");
        self.add_shortcut("<Control>3", "win.view-list");
        self.add_shortcut("<Control>4", "win.view-devices");
        self.add_shortcut("<Control>h", "win.toggle-hidden");
        self.add_shortcut("<Control>t", "win.new-tab");
        self.add_shortcut("<Control>w", "win.close-tab");
        self.add_shortcut("<Control>b", "win.toggle-sidebar");
        self.add_shortcut("<Control>comma", "win.preferences");
        self.add_shortcut("Return", "win.open");
        self.add_shortcut("KP_Enter", "win.open");
    }

    fn toggle_sidebar(self: &Rc<Self>) {
        let saved = self.config.borrow().sidebar_width.max(150);
        let cur = self.paned.position();
        if cur <= 50 {
            self.paned.set_position(saved);
        } else {
            self.paned.set_position(0);
        }
    }

    // ================= menus =================

    fn build_menu_model() -> gio::Menu {
        let menu = gio::Menu::new();

        let file_menu = gio::Menu::new();
        file_menu.append(Some(i18n::t("action.new_tab").as_str()), Some("win.new-tab"));
        file_menu.append(
            Some(i18n::t("action.close_tab").as_str()),
            Some("win.close-tab"),
        );
        file_menu.append_section(None, &gio::Menu::new());
        file_menu.append(
            Some(i18n::t("action.new_folder").as_str()),
            Some("win.new-folder"),
        );
        file_menu.append(
            Some(i18n::t("action.new_file").as_str()),
            Some("win.new-file"),
        );
        file_menu.append_section(None, &gio::Menu::new());
        file_menu.append(
            Some(i18n::t("action.open_new_tab").as_str()),
            Some("win.open-new-tab"),
        );
        file_menu.append(
            Some(i18n::t("action.open_terminal").as_str()),
            Some("win.open-terminal"),
        );
        file_menu.append_section(None, &gio::Menu::new());
        file_menu.append(Some(i18n::t("action.rename").as_str()), Some("win.rename"));
        file_menu.append(Some(i18n::t("action.delete").as_str()), Some("win.trash"));
        file_menu.append_section(None, &gio::Menu::new());
        file_menu.append(
            Some(i18n::t("action.properties").as_str()),
            Some("win.properties"),
        );
        menu.append_submenu(Some(i18n::t("menu.file").as_str()), &file_menu);

        let edit_menu = gio::Menu::new();
        edit_menu.append(Some(i18n::t("action.copy").as_str()), Some("win.copy"));
        edit_menu.append(Some(i18n::t("action.cut").as_str()), Some("win.cut"));
        edit_menu.append(Some(i18n::t("action.paste").as_str()), Some("win.paste"));
        edit_menu.append_section(None, &gio::Menu::new());
        edit_menu.append(
            Some(i18n::t("action.select_all").as_str()),
            Some("win.select-all"),
        );
        edit_menu.append(
            Some(i18n::t("action.open_with").as_str()),
            Some("win.open-with"),
        );
        edit_menu.append_section(None, &gio::Menu::new());
        edit_menu.append(
            Some(i18n::t("action.preferences").as_str()),
            Some("win.preferences"),
        );
        menu.append_submenu(Some(i18n::t("menu.edit").as_str()), &edit_menu);

        let view_menu = gio::Menu::new();
        view_menu.append(
            Some(i18n::t("action.view_icons").as_str()),
            Some("win.view-icons"),
        );
        view_menu.append(
            Some(i18n::t("action.view_compact").as_str()),
            Some("win.view-compact"),
        );
        view_menu.append(
            Some(i18n::t("action.view_list").as_str()),
            Some("win.view-list"),
        );
        view_menu.append(
            Some(i18n::t("action.view_devices").as_str()),
            Some("win.view-devices"),
        );
        view_menu.append_section(None, &gio::Menu::new());
        view_menu.append(
            Some(i18n::t("prefs.show_hidden").as_str()),
            Some("win.toggle-hidden"),
        );
        view_menu.append(
            Some(i18n::t("action.preview").as_str()),
            Some("win.toggle-preview"),
        );
        view_menu.append(
            Some(i18n::t("action.toggle_sidebar").as_str()),
            Some("win.toggle-sidebar"),
        );
        let sec_menu = gio::Menu::new();
        for (suffix, key) in [
            ("personal", "sidebar.personal"),
            ("bookmarks", "sidebar.bookmarks"),
            ("filesystem", "sidebar.filesystem"),
            ("devices", "sidebar.devices"),
            ("locations", "sidebar.locations"),
        ] {
            sec_menu.append(
                Some(i18n::t(key).as_str()),
                Some(format!("win.section-{}", suffix).as_str()),
            );
        }
        view_menu.append_submenu(
            Some(i18n::t("menu.sidebar_sections").as_str()),
            &sec_menu,
        );
        view_menu.append(Some(i18n::t("action.search").as_str()), Some("win.search"));
        view_menu.append(Some(i18n::t("action.split").as_str()), Some("win.split"));
        menu.append_submenu(Some(i18n::t("menu.view").as_str()), &view_menu);

        let go_menu = gio::Menu::new();
        go_menu.append(Some(i18n::t("action.back").as_str()), Some("win.back"));
        go_menu.append(
            Some(i18n::t("action.forward").as_str()),
            Some("win.forward"),
        );
        go_menu.append(Some(i18n::t("action.up").as_str()), Some("win.up"));
        go_menu.append(
            Some(i18n::t("action.refresh").as_str()),
            Some("win.refresh"),
        );
        menu.append_submenu(Some(i18n::t("menu.go").as_str()), &go_menu);

        let bm_menu = gio::Menu::new();
        bm_menu.append(
            Some(i18n::t("action.add_bookmark").as_str()),
            Some("win.bookmark"),
        );
        bm_menu.append(
            Some(i18n::t("action.empty_trash").as_str()),
            Some("win.empty-trash"),
        );
        menu.append_submenu(Some(i18n::t("menu.bookmarks").as_str()), &bm_menu);

        let tabs_menu = gio::Menu::new();
        tabs_menu.append(Some(i18n::t("action.new_tab").as_str()), Some("win.new-tab"));
        tabs_menu.append(
            Some(i18n::t("action.close_tab").as_str()),
            Some("win.close-tab"),
        );
        tabs_menu.append(
            Some(i18n::t("action.close_other_tabs").as_str()),
            Some("win.close-other-tabs"),
        );
        menu.append_submenu(Some(i18n::t("menu.tabs").as_str()), &tabs_menu);

        let help_menu = gio::Menu::new();
        help_menu.append(
            Some(i18n::t("action.about").as_str()),
            Some("win.about"),
        );
        help_menu.append(
            Some(i18n::t("action.preferences").as_str()),
            Some("win.preferences"),
        );
        menu.append_submenu(Some(i18n::t("menu.help").as_str()), &help_menu);

        menu
    }

    /// Accept file drops on sidebar location lists and the tree: dropped
    /// files are moved into the row's folder.
    fn setup_sidebar_drops(self: &Rc<Self>) {
        // Personal / bookmarks / filesystem lists.
        for list in [&self.bookmarks_box, &self.fs_box] {
            let dt = gtk4::DropTarget::new(
                glib::types::Type::STRING,
                gdk4::DragAction::MOVE | gdk4::DragAction::COPY,
            );
            let this = Rc::clone(self);
            let list_pick = list.clone();
            let list_ctrl = list.clone();
            dt.connect_drop(move |_, value, _x, y| {
                let paths = uris_from_value(value);
                if paths.is_empty() {
                    return false;
                }
                let Some(row) = list_pick.row_at_y(y as i32) else {
                    return false;
                };
                let name = row.widget_name().to_string();
                let Some(p) = name.strip_prefix("path:") else {
                    return false;
                };
                let dest = PathBuf::from(p);
                this.with_tab(|t| t.move_entries_to(paths.clone(), dest.clone()));
                true
            });
            list_ctrl.add_controller(dt);
        }

        // Devices list: drop onto a mounted device moves files there.
        {
            let dt = gtk4::DropTarget::new(
                glib::types::Type::STRING,
                gdk4::DragAction::MOVE | gdk4::DragAction::COPY,
            );
            let this = Rc::clone(self);
            let list = self.devices_box.clone();
            dt.connect_drop(move |_, value, _x, y| {
                let paths = uris_from_value(value);
                if paths.is_empty() {
                    return false;
                }
                let Some(row) = list.row_at_y(y as i32) else {
                    return false;
                };
                let name = row.widget_name().to_string();
                let Some(idx_s) = name.strip_prefix("dev:") else {
                    return false;
                };
                let Ok(i) = idx_s.parse::<usize>() else {
                    return false;
                };
                let Some(dev) = devices::list_devices().get(i).cloned() else {
                    return false;
                };
                let DeviceKind::Mounted { path } = &dev.kind else {
                    return false;
                };
                let dest = path.clone();
                this.with_tab(|t| t.move_entries_to(paths.clone(), dest.clone()));
                true
            });
            self.devices_box.add_controller(dt);
        }

        // Tree: drop onto a folder node moves files into it.
        {
            let dt = gtk4::DropTarget::new(
                glib::types::Type::STRING,
                gdk4::DragAction::MOVE | gdk4::DragAction::COPY,
            );
            let this = Rc::clone(self);
            dt.connect_drop(move |_, value, x, y| {
                let paths = uris_from_value(value);
                if paths.is_empty() {
                    return false;
                }
                let Some((Some(tree_path), _c, _cx, _cy)) =
                    this.tree_view.path_at_pos(x as i32, y as i32)
                else {
                    return false;
                };
                let Some(iter) = this.tree_store.iter(&tree_path) else {
                    return false;
                };
                if !this.tree_iter_block(&iter).is_empty() {
                    return false;
                }
                let node = PathBuf::from(this.tree_iter_path(&iter));
                if node.as_os_str().is_empty() {
                    return false;
                }
                this.with_tab(|t| t.move_entries_to(paths.clone(), node.clone()));
                true
            });
            self.tree_view.add_controller(dt);
        }
    }

    fn setup_context_menus(self: &Rc<Self>) {
        // Sidebar devices: Open/Mount/Eject/Safely Remove.
        {
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(3);
            let this = Rc::downgrade(&self);
            gesture.connect_pressed(move |_g, n_press, x, y| {
                if n_press != 1 {
                    return;
                }
                let Some(this) = this.upgrade() else { return };
                let Some(widget) = this.devices_box.pick(x, y, gtk4::PickFlags::DEFAULT) else {
                    return;
                };
                let mut cur = Some(widget);
                let mut idx: Option<usize> = None;
                while let Some(w) = cur {
                    let name = w.widget_name().to_string();
                    if let Some(i) = name.strip_prefix("dev:") {
                        idx = i.parse().ok();
                        break;
                    }
                    cur = w.parent();
                }
                let Some(i) = idx else { return };
                let Some(dev) = devices::list_devices().get(i).cloned() else {
                    return;
                };
                for row in Self::listbox_rows(&this.devices_box) {
                    if row.widget_name() == format!("dev:{}", i) {
                        this.devices_box.select_row(Some(&row));
                        break;
                    }
                }
                this.show_device_menu(&this.devices_box, &dev, x, y);
            });
            self.devices_box.add_controller(gesture);
        }

        // Tree devices: same menu.
        {
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(3);
            let this = Rc::downgrade(&self);
            gesture.connect_pressed(move |_g, n_press, x, y| {
                if n_press != 1 {
                    return;
                }
                let Some(this) = this.upgrade() else { return };
                let Some((Some(path), _col, _, _)) =
                    this.tree_view.path_at_pos(x as i32, y as i32)
                else {
                    return;
                };
                let Some(iter) = this.tree_store.iter(&path) else { return };
                let block = this.tree_iter_block(&iter);
                if let Some(col) = this.tree_view.columns().first() {
                    <gtk4::TreeView as gtk4::prelude::TreeViewExt>::set_cursor(&this.tree_view, &path, Some(col), false);
                }
                if block.is_empty() {
                    let node = PathBuf::from(this.tree_iter_path(&iter));
                    if node.as_os_str().is_empty() {
                        return;
                    }
                    this.show_path_menu(&this.tree_view, &node, x, y);
                } else if let Some(dev) = devices::list_devices()
                    .into_iter()
                    .find(|d| d.block_path == block)
                {
                    this.show_device_menu(&this.tree_view, &dev, x, y);
                }
            });
            self.tree_view.add_controller(gesture);
        }

        // Right-click on sidebar location lists (personal/bookmarks/fs).
        for list in [&self.bookmarks_box, &self.fs_box] {
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(3);
            let this = Rc::downgrade(&self);
            let list_pick = list.clone();
            let list_ctrl = list.clone();
            gesture.connect_pressed(move |_g, n_press, x, y| {
                if n_press != 1 {
                    return;
                }
                let Some(this) = this.upgrade() else { return };
                let Some(widget) = list_pick.pick(x, y, gtk4::PickFlags::DEFAULT) else {
                    return;
                };
                let mut cur = Some(widget);
                let mut path: Option<PathBuf> = None;
                while let Some(w) = cur {
                    if let Some(row) = w.downcast_ref::<gtk4::ListBoxRow>() {
                        if let Some(tip) = row.tooltip_text() {
                            let p = PathBuf::from(tip.to_string());
                            if p.is_dir() {
                                path = Some(p);
                            }
                        }
                        break;
                    }
                    cur = w.parent();
                }
                let Some(path) = path else { return };
                this.show_path_menu(&list_pick, &path, x, y);
            });
            list_ctrl.add_controller(gesture);
        }
    }

    /// Context menu for a filesystem path (tree folders, sidebar locations).
    fn show_path_menu<W: gtk4::prelude::IsA<gtk4::Widget> + 'static>(
        self: &Rc<Self>,
        anchor: &W,
        path: &Path,
        x: f64,
        y: f64,
    ) {
        let popover = gtk4::Popover::new();
        let box_ = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        box_.set_margin_top(6);
        box_.set_margin_bottom(6);
        box_.set_margin_start(6);
        box_.set_margin_end(6);

        let add = |icon: &str, label: String, f: Rc<dyn Fn(&Rc<Self>)>| {
            let btn = gtk4::Button::new();
            btn.set_icon_name(icon);
            btn.set_label(&label);
            btn.add_css_class("flat");
            let weak = Rc::downgrade(&self);
            btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    f(&this);
                }
            });
            box_.append(&btn);
        };

        let p_nav = path.to_path_buf();
        add("document-open", i18n::t("action.open"), Rc::new(move |w| {
            w.with_tab(|t| t.navigate_to(p_nav.clone(), true));
        }));
        let p_tab = path.to_path_buf();
        add("tab-new", i18n::t("action.open_new_tab"), Rc::new(move |w| {
            w.create_tab(p_tab.clone());
        }));
        let p_term = path.to_path_buf();
        add("utilities-terminal", i18n::t("action.open_terminal"), Rc::new(move |w| {
            w.with_tab(|t| t.open_terminal_in(p_term.clone()));
        }));
        let p_copy = path.to_path_buf();
        add("edit-copy", i18n::t("action.copy_path"), Rc::new(move |w| {
            let _ = w;
            if let Some(d) = gdk4::Display::default() {
                d.clipboard().set_text(&p_copy.display().to_string());
            }
        }));

        popover.set_child(Some(&box_));
        popover.set_parent(anchor);
        popover.set_pointing_to(Some(&gdk4::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.popup();
    }

    fn show_device_menu<W: gtk4::prelude::IsA<gtk4::Widget> + 'static>(
        self: &Rc<Self>,
        anchor: &W,
        dev: &devices::Device,
        x: f64,
        y: f64,
    ) {
        let popover = gtk4::Popover::new();
        let box_ = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        box_.set_margin_top(6);
        box_.set_margin_bottom(6);
        box_.set_margin_start(6);
        box_.set_margin_end(6);

        let block = dev.block_path.clone();
        let add = |icon: &str, label: String, f: Rc<dyn Fn(&Rc<Self>)>| {
            let btn = gtk4::Button::new();
            btn.set_icon_name(icon);
            btn.set_label(&label);
            btn.add_css_class("flat");
            let weak = Rc::downgrade(&self);
            btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    f(&this);
                }
            });
            box_.append(&btn);
        };

        match &dev.kind {
            DeviceKind::Mounted { path } => {
                let p_open = path.clone();
                add("document-open", i18n::t("action.open"), Rc::new(move |w| {
                    w.with_tab(|t| t.navigate_to(p_open.clone(), true));
                }));
                let p_ej = path.clone();
                let b_ej = block.clone();
                add("media-eject", i18n::t("action.eject"), Rc::new(move |w| {
                    w.with_tab(|t| {
                        if b_ej.is_empty() {
                            t.eject_path(p_ej.clone());
                        } else {
                            t.eject_device_by_block(&b_ej);
                        }
                    });
                }));
                let p_safe = path.clone();
                let b_safe = block.clone();
                add("system-shutdown", i18n::t("action.safe_remove"), Rc::new(move |w| {
                    w.with_tab(|t| {
                        if b_safe.is_empty() {
                            t.eject_path(p_safe.clone());
                        } else {
                            t.safe_remove_device_by_block(&b_safe);
                        }
                    });
                }));
            }
            DeviceKind::Mountable | DeviceKind::Encrypted => {
                let b_open = block.clone();
                add("drive-removable-media", i18n::t("action.open"), Rc::new(move |w| {
                    w.with_tab(|t| t.activate_device_by_block(&b_open));
                }));
            }
            DeviceKind::Unmounted => {}
        }

        popover.set_child(Some(&box_));
        popover.set_parent(anchor);
        popover.set_pointing_to(Some(&gdk4::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.popup();
    }

    fn apply_theme(theme: &str) {
        let scheme = match theme {
            "light" => adw::ColorScheme::ForceLight,
            "dark" => adw::ColorScheme::ForceDark,
            _ => adw::ColorScheme::Default,
        };
        adw::StyleManager::default().set_color_scheme(scheme);
    }

    // ================= network locations =================

    /// "Connect to Server" dialog: mounts an sftp:// (or other gvfs) URI and
    /// navigates to the resulting local (gvfs) path.
    fn connect_to_server(self: &Rc<Self>) {
        let win = self.window.clone();
        let dialog = gtk4::Dialog::builder()
            .title(&i18n::t("dialog.connect_server"))
            .transient_for(&win)
            .modal(true)
            .default_width(420)
            .build();
        let content = dialog.content_area();
        let entry = gtk4::Entry::builder()
            .placeholder_text(&i18n::t("dialog.server_placeholder"))
            .build();
        entry.set_margin_start(12);
        entry.set_margin_end(12);
        entry.set_margin_top(12);
        content.append(&entry);
        dialog.add_button(&i18n::t("dialog.cancel"), gtk4::ResponseType::Cancel);
        dialog.add_button(&i18n::t("dialog.connect"), gtk4::ResponseType::Ok);
        dialog.set_default_response(gtk4::ResponseType::Ok);

        let this = Rc::clone(self);
        dialog.connect_response(move |dlg, resp| {
            if resp == gtk4::ResponseType::Ok {
                let mut text = entry.text().trim().to_string();
                if text.is_empty() {
                    dlg.close();
                    return;
                }
                if !text.contains("://") {
                    text = format!("sftp://{}", text);
                }
                let this2 = Rc::clone(&this);
                let (tx, rx) = std::sync::mpsc::channel::<Result<PathBuf, String>>();
                std::thread::spawn(move || {
                    let _ = tx.send(mount_uri(&text));
                });
                glib::timeout_add_local(Duration::from_millis(150), move || {
                    match rx.try_recv() {
                        Ok(Ok(p)) => {
                            this2.with_tab(|t| t.navigate_to(p, true));
                            this2.refresh_devices_sidebar();
                            glib::ControlFlow::Break
                        }
                        Ok(Err(e)) => {
                            this2.toast(&e);
                            glib::ControlFlow::Break
                        }
                        Err(_) => glib::ControlFlow::Continue,
                    }
                });
            }
            dlg.close();
        });
        dialog.present();
    }

    // ================= preferences =================

    fn show_about(self: &Rc<Self>) {
        let about = gtk4::AboutDialog::builder()
            .program_name("Raja")
            .version(env!("CARGO_PKG_VERSION"))
            .comments(&format!(
                "{}\n\n{}",
                i18n::t("about.developer"),
                i18n::t("app.tagline")
            ))
            .website("https://github.com/alexpseletr")
            .website_label("github.com/alexpseletr")
            .transient_for(&self.window)
            .build();
        about.present();
    }

    fn show_preferences(self: &Rc<Self>) {
        let win = &self.window;
        let dialog = gtk4::Dialog::builder()
            .title(&i18n::t("prefs.title"))
            .transient_for(win)
            .modal(true)
            .default_width(460)
            .build();
        let content = dialog.content_area();

        let notebook = gtk4::Notebook::new();
        notebook.set_margin_start(12);
        notebook.set_margin_end(12);
        notebook.set_margin_top(12);

        let general = gtk4::Grid::new();
        general.set_row_spacing(10);
        general.set_column_spacing(16);
        general.set_margin_start(8);
        general.set_margin_end(8);
        general.set_margin_top(8);
        general.set_margin_bottom(8);

        let cfg = self.config.borrow().clone();

        let lang = gtk4::ComboBoxText::new();
        for (id, label) in [
            ("system", i18n::t("prefs.language.system")),
            ("en", "English".into()),
            ("pt", "Português".into()),
            ("es", "Español".into()),
        ] {
            lang.append(Some(id), &label);
        }
        lang.set_active_id(Some(cfg.language.as_str()));

        let hidden = gtk4::CheckButton::with_label(&i18n::t("prefs.show_hidden"));
        hidden.set_active(cfg.show_hidden);

        let view = gtk4::ComboBoxText::new();
        for (id, label) in [
            ("icons", i18n::t("action.view_icons")),
            ("compact", i18n::t("action.view_compact")),
            ("list", i18n::t("action.view_list")),
            ("devices", i18n::t("action.view_devices")),
        ] {
            view.append(Some(id), &label);
        }
        view.set_active_id(Some(match cfg.view_mode {
            ViewMode::Icons => "icons",
            ViewMode::Compact => "compact",
            ViewMode::List => "list",
            ViewMode::Devices => "devices",
        }));

        let sort = gtk4::ComboBoxText::new();
        for (id, label) in [
            ("name", i18n::t("prefs.sort.name")),
            ("size", i18n::t("prefs.sort.size")),
            ("date", i18n::t("prefs.sort.date")),
            ("type", i18n::t("prefs.sort.type")),
        ] {
            sort.append(Some(id), &label);
        }
        sort.set_active_id(Some(match cfg.sort_key {
            SortKey::Name => "name",
            SortKey::Size => "size",
            SortKey::Date => "date",
            SortKey::Type => "type",
        }));

        let ascending = gtk4::CheckButton::with_label(&i18n::t("prefs.ascending"));
        ascending.set_active(cfg.sort_ascending);

        let permanent_delete =
            gtk4::CheckButton::with_label(&i18n::t("prefs.permanent_delete"));
        permanent_delete.set_active(cfg.permanent_delete);

        let preview_images = gtk4::CheckButton::with_label(&i18n::t("prefs.preview_images"));
        preview_images.set_active(cfg.preview_images);

        let single_click = gtk4::CheckButton::with_label(&i18n::t("prefs.single_click"));
        single_click.set_active(cfg.single_click);

        let folders_first = gtk4::CheckButton::with_label(&i18n::t("prefs.folders_first"));
        folders_first.set_active(cfg.folders_first);

        let theme = gtk4::ComboBoxText::new();
        for (id, key) in [
            ("system", "prefs.theme.system"),
            ("light", "prefs.theme.light"),
            ("dark", "prefs.theme.dark"),
        ] {
            theme.append(Some(id), &i18n::t(key));
        }
        theme.set_active_id(Some(
            if ["system", "light", "dark"].contains(&cfg.theme.as_str()) {
                cfg.theme.as_str()
            } else {
                "system"
            },
        ));

        let icon_size = gtk4::ComboBoxText::new();
        for (id, key) in [
            ("small", "prefs.icon_size.small"),
            ("medium", "prefs.icon_size.medium"),
            ("large", "prefs.icon_size.large"),
        ] {
            icon_size.append(Some(id), &i18n::t(key));
        }
        icon_size.set_active_id(Some(
            if ["small", "medium", "large"].contains(&cfg.icon_size.as_str()) {
                cfg.icon_size.as_str()
            } else {
                "medium"
            },
        ));

        let columns = gtk4::ComboBoxText::new();
        columns.append(Some("0"), &i18n::t("prefs.items_per_row.auto"));
        for n in [4, 6, 8, 10, 12, 16] {
            columns.append(Some(&n.to_string()), &n.to_string());
        }
        let cols_id = if cfg.grid_columns > 0 {
            cfg.grid_columns.to_string()
        } else {
            "0".to_string()
        };
        columns.set_active_id(Some(cols_id.as_str()));

        let mut row = 0;
        let mut add_row = |grid: &gtk4::Grid, r: &mut i32, label: &str, widget: &gtk4::Widget| {
            let l = gtk4::Label::new(Some(label));
            l.set_xalign(0.0);
            grid.attach(&l, 0, *r, 1, 1);
            grid.attach(widget, 1, *r, 1, 1);
            *r += 1;
        };
        add_row(&general, &mut row, &i18n::t("prefs.language"), lang.upcast_ref());
        add_row(&general, &mut row, &i18n::t("prefs.theme"), theme.upcast_ref());
        add_row(&general, &mut row, &i18n::t("prefs.show_hidden"), hidden.upcast_ref());
        add_row(&general, &mut row, &i18n::t("prefs.default_view"), view.upcast_ref());
        add_row(&general, &mut row, &i18n::t("prefs.sort"), sort.upcast_ref());
        add_row(&general, &mut row, &i18n::t("prefs.sort_order"), ascending.upcast_ref());
        add_row(
            &general,
            &mut row,
            &i18n::t("prefs.items_per_row"),
            columns.upcast_ref(),
        );
        add_row(
            &general,
            &mut row,
            &i18n::t("prefs.icon_size"),
            icon_size.upcast_ref(),
        );
        add_row(
            &general,
            &mut row,
            &i18n::t("prefs.permanent_delete"),
            permanent_delete.upcast_ref(),
        );
        add_row(
            &general,
            &mut row,
            &i18n::t("prefs.preview_images"),
            preview_images.upcast_ref(),
        );
        add_row(
            &general,
            &mut row,
            &i18n::t("prefs.single_click"),
            single_click.upcast_ref(),
        );
        add_row(
            &general,
            &mut row,
            &i18n::t("prefs.folders_first"),
            folders_first.upcast_ref(),
        );

        notebook.append_page(&general, Some(&gtk4::Label::new(Some(&i18n::t("prefs.title")))));
        content.append(&notebook);
        dialog.add_button(&i18n::t("dialog.cancel"), gtk4::ResponseType::Cancel);
        dialog.add_button(&i18n::t("dialog.confirm"), gtk4::ResponseType::Ok);

        let this = Rc::downgrade(self);
        dialog.connect_response(move |dlg, resp| {
            if resp == gtk4::ResponseType::Ok {
                if let Some(this) = this.upgrade() {
                    {
                        let mut cfg = this.config.borrow_mut();
                        cfg.language = lang.active_id().map(|s| s.to_string()).unwrap_or_default();
                        cfg.show_hidden = hidden.is_active();
                        cfg.view_mode = match view.active_id().as_deref() {
                            Some("compact") => ViewMode::Compact,
                            Some("list") => ViewMode::List,
                            Some("devices") => ViewMode::Devices,
                            _ => ViewMode::Icons,
                        };
                        cfg.sort_key = match sort.active_id().as_deref() {
                            Some("size") => SortKey::Size,
                            Some("date") => SortKey::Date,
                            Some("type") => SortKey::Type,
                            _ => SortKey::Name,
                        };
                        cfg.sort_ascending = ascending.is_active();
                        cfg.permanent_delete = permanent_delete.is_active();
                        cfg.preview_images = preview_images.is_active();
                        cfg.single_click = single_click.is_active();
                        cfg.folders_first = folders_first.is_active();
                        cfg.grid_columns = columns
                            .active_id()
                            .and_then(|s| s.parse::<i32>().ok())
                            .unwrap_or(0);
                        cfg.theme = theme
                            .active_id()
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| "system".into());
                        cfg.icon_size = icon_size
                            .active_id()
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| "medium".into());
                        // Picking a preset clears any manual zoom level.
                        cfg.icon_zoom = 0;
                        Self::apply_theme(&cfg.theme);
                    }
                    let mode = this.config.borrow().view_mode;
                    for tab in this.all_tabs() {
                        tab.set_view_mode(mode);
                        tab.apply_prefs();
                        tab.refresh();
                    }
                    this.save_config_quiet();
                    this.update_toolbar();
                }
            }
            dlg.close();
        });
        dialog.present();
    }
}

fn trash_files_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("Trash/files")
}

fn has_subdir(path: &Path) -> bool {
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                return true;
            }
        }
    }
    false
}

/// Parse a `text/uri-list` drop value into local paths.
fn uris_from_value(value: &glib::Value) -> Vec<PathBuf> {
    let text = value.get::<String>().unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            glib::filename_from_uri(l.trim())
                .ok()
                .map(|(p, _)| p)
        })
        .collect()
}

/// Mount a gvfs URI (e.g. sftp://user@host) and return its local path.
fn mount_uri(uri: &str) -> Result<PathBuf, String> {
    use std::process::Command;
    let out = Command::new("gio")
        .args(["mount", uri])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("gio mount {} failed", uri)
        } else {
            err
        });
    }
    let info = Command::new("gio")
        .args(["info", uri])
        .output()
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&info.stdout);
    for line in text.lines() {
        if let Some(p) = line.trim().strip_prefix("local path:") {
            let p = p.trim();
            if !p.is_empty() {
                return Ok(PathBuf::from(p));
            }
        }
    }
    Err("mounted but local path unknown".into())
}
