use crate::config::{Config, SortKey, ViewMode};
use crate::devices::{self, Device, DeviceKind};
use crate::i18n;
use crate::model::{self, FileEntry};
use crate::window::FmWindow;
use gio::prelude::*;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::time::Duration;

fn dialog(title: &str, width: i32, parent: Option<&gtk4::ApplicationWindow>) -> gtk4::Dialog {
    let mut builder = gtk4::Dialog::builder()
        .title(title)
        .modal(true)
        .default_width(width);
    if let Some(w) = parent {
        builder = builder.transient_for(w);
    }
    builder.build()
}

/// State that belongs to a single tab.
pub(crate) struct Shared {
    pub config: Rc<RefCell<Config>>,
    pub current_dir: RefCell<PathBuf>,
    pub history: RefCell<Vec<PathBuf>>,
    pub history_pos: Cell<usize>,
    /// Shared between tabs so copy/cut in one tab can be pasted in another.
    pub clipboard: Rc<RefCell<Option<(Vec<PathBuf>, bool)>>>,
    pub entries: RefCell<Vec<FileEntry>>,
    pub devices_cache: RefCell<Vec<Device>>,
    pub search_active: Cell<bool>,
    pub search_query: RefCell<String>,
    /// Which side pane (0 = left, 1 = right) this tab belongs to.
    pub pane_index: usize,
    /// Window handle so drag sources can mark which pane a drag came from.
    pub window: Weak<FmWindow>,
}

impl Shared {
    fn new(
        config: Rc<RefCell<Config>>,
        clipboard: Rc<RefCell<Option<(Vec<PathBuf>, bool)>>>,
        window: Weak<FmWindow>,
        pane_index: usize,
    ) -> Self {
        Self {
            config,
            window,
            pane_index,
            current_dir: RefCell::new(PathBuf::from("/")),
            history: RefCell::new(vec![PathBuf::from("/")]),
            history_pos: Cell::new(0),
            clipboard,
            entries: RefCell::new(Vec::new()),
            devices_cache: RefCell::new(Vec::new()),
            search_active: Cell::new(false),
            search_query: RefCell::new(String::new()),
        }
    }
}

/// One independent folder view (its own location, history, selection and mode).
pub struct Tab {
    pub(crate) shared: Rc<Shared>,
    /// Widget placed inside the notebook page.
    pub root: gtk4::Box,
    /// Widget used as the notebook tab label.
    pub tab_label: gtk4::Box,
    label: gtk4::Label,
    stack: gtk4::Stack,
    grid_view: gtk4::GridView,
    list_box: gtk4::ListBox,
    devices_view: gtk4::ListBox,
    store: gio::ListStore,
    selection: gtk4::MultiSelection,
    search_bar: gtk4::Revealer,
    search_entry: gtk4::Entry,
    search_subfolders: gtk4::CheckButton,
    search_close: gtk4::Button,
    status_label: gtk4::Label,
    status_sel_label: gtk4::Label,
    status_space_label: gtk4::Label,
    preview_reveal: gtk4::Revealer,
    preview_name: gtk4::Label,
    preview_image: gtk4::Picture,
    preview_hidden: Cell<bool>,
    preview_hover: Cell<bool>,
    preview_right: Cell<bool>,
    hover_path: RefCell<Option<PathBuf>>,
    type_buf: RefCell<String>,
    type_last: Cell<std::time::Instant>,
    type_hint: gtk4::Label,
    grid_items: Rc<RefCell<std::collections::HashMap<u32, glib::object::WeakRef<gtk4::Widget>>>>,
    view_paned: gtk4::Paned,
    window: Weak<FmWindow>,
}

impl Tab {
    pub fn build(
        window: Weak<FmWindow>,
        config: Rc<RefCell<Config>>,
        clipboard: Rc<RefCell<Option<(Vec<PathBuf>, bool)>>>,
        pane_index: usize,
    ) -> Rc<Self> {
        let shared = Rc::new(Shared::new(config, clipboard, window.clone(), pane_index));

        // ---------- search bar ----------
        let search_bar = gtk4::Revealer::builder()
            .transition_type(gtk4::RevealerTransitionType::SlideDown)
            .build();
        let search_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        search_box.add_css_class("search-popup");
        search_box.set_hexpand(true);
        search_box.set_margin_start(8);
        search_box.set_margin_end(8);
        search_box.set_margin_top(6);
        search_box.set_margin_bottom(6);
        let search_entry = gtk4::Entry::builder()
            .placeholder_text(&i18n::t("search.placeholder"))
            .hexpand(true)
            .build();
        let search_subfolders = gtk4::CheckButton::with_label(&i18n::t("search.recursive"));
        search_subfolders.set_active(true);
        let search_close = gtk4::Button::from_icon_name("window-close");
        search_close.add_css_class("flat");
        search_close.set_tooltip_text(Some(&i18n::t("action.close")));
        search_box.append(&search_entry);
        search_box.append(&search_subfolders);
        search_box.append(&search_close);
        search_bar.set_child(Some(&search_box));
        search_bar.set_reveal_child(false);

        // ---------- icon / compact view ----------
        let store = gio::ListStore::new::<gtk4::StringObject>();
        let selection = gtk4::MultiSelection::new(Some(store.clone().upcast::<gio::ListModel>()));
        let grid_view = gtk4::GridView::new(
            Some(selection.clone().upcast::<gtk4::SelectionModel>()),
            None::<gtk4::SignalListItemFactory>,
        );
        grid_view.set_orientation(gtk4::Orientation::Vertical);
        grid_view.set_enable_rubberband(true);
        grid_view.set_max_columns(14);
        grid_view.set_min_columns(2);

        // Position -> item widget registry so inline rename can find the
        // exact grid item (GridView does not expose item widgets).
        let grid_items = Rc::new(RefCell::new(std::collections::HashMap::new()));

        // Ctrl+scroll zooms the grid icons (browser-style).
        {
            let shared_z = Rc::clone(&shared);
            let gi_z = Rc::clone(&grid_items);
            let acc = Rc::new(Cell::new(0.0f64));
            let ctl = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
            ctl.connect_scroll(move |c, _dx, dy| {
                let state = c.current_event_state();
                if !state.contains(gdk4::ModifierType::CONTROL_MASK) {
                    return glib::Propagation::Proceed;
                }
                let mut a = acc.get() + dy;
                while a.abs() >= 1.0 {
                    let step = if a > 0.0 { -8 } else { 8 };
                    a -= a.signum();
                    zoom_icons(&shared_z.config, &gi_z, step);
                }
                acc.set(a);
                glib::Propagation::Stop
            });
            grid_view.add_controller(ctl);
        }

        let factory = gtk4::SignalListItemFactory::new();
        {
            let shared = Rc::clone(&shared);
            factory.connect_setup(move |_, obj| {
                let Some(list_item) = obj.downcast_ref::<gtk4::ListItem>() else {
                    return;
                };
                let box_ = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
                box_.set_halign(gtk4::Align::Center);
                box_.add_css_class("raja-file-item");
                let img = gtk4::Image::builder().pixel_size(48).build();
                img.set_valign(gtk4::Align::Center);
                img.set_halign(gtk4::Align::Center);
                let label = gtk4::Label::new(None);
                label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                label.set_max_width_chars(14);
                label.set_single_line_mode(true);
                label.set_justify(gtk4::Justification::Center);
                box_.append(&img);
                box_.append(&label);
                // Drag source: resolves the entry path at drag time.
                let li = list_item.clone();
                let shared2 = Rc::clone(&shared);
                let shared_ds = Rc::clone(&shared);
                let ds = gtk4::DragSource::new();
                ds.set_actions(gdk4::DragAction::COPY | gdk4::DragAction::MOVE);
                ds.connect_prepare(move |_, _, _| {
                    let pos = li.position();
                    let entries = shared2.entries.borrow();
                    let e = entries.get(pos as usize)?;
                    uri_drag_provider(&e.path)
                });
                mark_drag_pane(&ds, &shared_ds);
                box_.add_controller(ds);
                list_item.set_child(Some(&box_));
                list_item.set_activatable(true);
            });
        }
        {
            let shared = Rc::clone(&shared);
            let gv = grid_view.clone();
            let gi = Rc::clone(&grid_items);
            factory.connect_bind(move |_, obj| {
                let Some(list_item) = obj.downcast_ref::<gtk4::ListItem>() else {
                    return;
                };
                let Some(child) = list_item.child() else { return };
                let Ok(box_) = child.downcast::<gtk4::Box>() else {
                    return;
                };
                let position = list_item.position();
                box_.set_widget_name(&format!("raja-idx-{}", position));
                gi.borrow_mut().insert(
                    position,
                    box_.clone().upcast::<gtk4::Widget>().downgrade(),
                );
                // Size each item so the configured (or automatic) number of
                // columns fits the available width. Long unbroken filenames
                // must not widen the item or the grid computes too few
                // columns.
                let iw = {
                    let cols = shared.config.borrow().grid_columns;
                    let w = gv.width();
                    let iw = if cols > 0 && w > 100 {
                        ((w - 4) / cols.clamp(2, 24)).max(44)
                    } else if w > 100 {
                        let n = (w / 130).clamp(2, 14);
                        (w / n).max(90)
                    } else {
                        0
                    };
                    if iw > 0 {
                        box_.set_size_request(iw, -1);
                        Some(iw)
                    } else {
                        box_.set_size_request(-1, -1);
                        None
                    }
                };
                let entries = shared.entries.borrow();
                let Some(entry) = entries.get(position as usize) else {
                    return;
                };
                let compact = matches!(shared.config.borrow().view_mode, ViewMode::Compact);
                let cfg = shared.config.borrow();
                let icon_px = if cfg.icon_zoom > 0 {
                    cfg.icon_zoom
                } else if compact {
                    32
                } else {
                    match cfg.icon_size.as_str() {
                        "small" => 32,
                        "large" => 64,
                        _ => {
                            if entry.is_dir {
                                48
                            } else {
                                40
                            }
                        }
                    }
                };
                // Shrink icon and label so the content actually fits the cell
                // when a fixed items-per-row is configured.
                let (icon_px, char_w) = if let Some(iw) = iw {
                    (
                        icon_px.min(iw - 12).max(24),
                        ((iw - 16) / 7).max(4),
                    )
                } else {
                    (icon_px, if compact { 10 } else { 14 })
                };
                let mut widget = box_.first_child();
                while let Some(w) = widget {
                    if let Some(img) = w.downcast_ref::<gtk4::Image>() {
                        if let Some(icon) = &entry.icon {
                            img.set_from_gicon(icon);
                        } else {
                            img.set_icon_name(Some(if entry.is_dir {
                                "folder"
                            } else {
                                "text-x-generic"
                            }));
                        }
                        img.set_pixel_size(icon_px);
                    } else if let Some(lbl) = w.downcast_ref::<gtk4::Label>() {
                        lbl.set_text(&entry.name);
                        lbl.set_max_width_chars(char_w);
                        lbl.set_tooltip_text(Some(&*entry.path.to_string_lossy()));
                    }
                    widget = w.next_sibling();
                }
            });
        }
        grid_view.set_factory(Some(&factory));

        // ---------- list view ----------
        let list_box = gtk4::ListBox::new();
        list_box.set_selection_mode(gtk4::SelectionMode::Multiple);
        list_box.set_activate_on_single_click(shared.config.borrow().single_click);

        // ---------- devices view ----------
        let devices_view = gtk4::ListBox::new();
        devices_view.set_selection_mode(gtk4::SelectionMode::Single);
        devices_view.set_hexpand(true);
        devices_view.set_vexpand(true);
        devices_view.add_css_class("devices-view");

        // ---------- stack ----------
        let stack = gtk4::Stack::new();
        stack.add_named(&grid_view, Some("icons"));
        stack.add_named(&list_box, Some("list"));
        stack.add_named(&devices_view, Some("devices"));
        let stack_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .hexpand(true)
            .vexpand(true)
            .child(&stack)
            .build();

        // ---------- preview pane ----------
        let preview_reveal = gtk4::Revealer::builder()
            .transition_type(gtk4::RevealerTransitionType::None)
            .build();
        let preview_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        preview_box.set_size_request(240, -1);
        let preview_caption = gtk4::Label::new(Some(&i18n::t("preview.title")));
        preview_caption.set_xalign(0.0);
        preview_caption.set_margin_start(10);
        preview_caption.set_margin_top(8);
        preview_caption.set_margin_bottom(4);
        preview_caption.add_css_class("caption");
        preview_caption.add_css_class("dim-label");
        let preview_name = gtk4::Label::new(None);
        preview_name.set_xalign(0.0);
        preview_name.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        preview_name.set_margin_start(10);
        preview_name.set_margin_end(10);
        preview_name.set_margin_bottom(6);
        let preview_scroll = gtk4::ScrolledWindow::builder()
            .vexpand(true)
            .hexpand(true)
            .build();
        let preview_image = gtk4::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk4::ContentFit::Contain)
            .build();
        preview_image.set_hexpand(true);
        preview_image.set_valign(gtk4::Align::Start);
        preview_scroll.set_child(Some(&preview_image));
        preview_box.append(&preview_caption);
        preview_box.append(&preview_name);
        preview_box.append(&preview_scroll);
        preview_reveal.set_child(Some(&preview_box));
        preview_reveal.set_reveal_child(false);
        preview_reveal.set_visible(false);

        let content_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        content_row.set_hexpand(true);
        content_row.set_vexpand(true);
        let view_paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        view_paned.set_start_child(Some(&stack_scroll));
        view_paned.set_hexpand(true);
        view_paned.set_vexpand(true);
        content_row.append(&view_paned);

        // Floating label showing the type-to-select buffer.
        let type_hint = gtk4::Label::new(None);
        type_hint.add_css_class("type-hint");
        type_hint.set_visible(false);
        type_hint.set_halign(gtk4::Align::Center);
        type_hint.set_valign(gtk4::Align::End);
        type_hint.set_margin_bottom(10);
        let content_overlay = gtk4::Overlay::new();
        content_overlay.set_hexpand(true);
        content_overlay.set_vexpand(true);
        content_overlay.set_child(Some(&content_row));
        content_overlay.add_overlay(&type_hint);
        // Preview floats over the right edge of the file area so opening it
        // never reflows the grid (which caused hover flicker).
        preview_reveal.set_halign(gtk4::Align::End);
        preview_reveal.set_valign(gtk4::Align::Fill);
        content_overlay.add_overlay(&preview_reveal);

        // ---------- status bar ----------
        let status_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        status_bar.set_margin_start(10);
        status_bar.set_margin_end(10);
        status_bar.set_margin_top(4);
        status_bar.set_margin_bottom(4);
        let status_label = gtk4::Label::new(None);
        status_label.set_halign(gtk4::Align::Start);
        status_label.set_hexpand(true);
        let status_sel_label = gtk4::Label::new(None);
        status_sel_label.set_halign(gtk4::Align::Center);
        let status_space_label = gtk4::Label::new(None);
        status_space_label.set_halign(gtk4::Align::End);
        status_bar.append(&status_label);
        status_bar.append(&status_sel_label);
        status_bar.append(&status_space_label);

        // ---------- tab label ----------
        let label = gtk4::Label::new(Some("…"));
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        label.set_hexpand(true);
        label.set_xalign(0.0);
        let close = gtk4::Button::from_icon_name("window-close");
        close.add_css_class("flat");
        close.set_tooltip_text(Some(&i18n::t("action.close_tab")));
        let tab_label = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        tab_label.append(&label);
        tab_label.append(&close);
        tab_label.set_margin_start(6);
        tab_label.set_margin_end(2);

        // ---------- assemble ----------
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        search_bar.set_hexpand(true);
        root.append(&search_bar);
        root.append(&content_overlay);
        root.append(&status_bar);

        let tab = Rc::new(Self {
            shared,
            root,
            tab_label,
            label,
            stack,
            grid_view,
            list_box,
            devices_view,
            store,
            selection,
            search_bar,
            search_entry,
            search_subfolders,
            search_close,
            status_label,
            status_sel_label,
            status_space_label,
            preview_reveal,
            preview_name,
            preview_image,
            preview_hidden: Cell::new(false),
            preview_hover: Cell::new(false),
            preview_right: Cell::new(true),
            hover_path: RefCell::new(None),
            type_buf: RefCell::new(String::new()),
            type_last: Cell::new(std::time::Instant::now() - Duration::from_secs(2)),
            type_hint,
            grid_items,
            view_paned,
            window,
        });

        // Preview pane only appears while hovering an image inside the file
        // area, and the revealer is hidden completely otherwise.
        {
            let this = Rc::downgrade(&tab);
            let motion = gtk4::EventControllerMotion::new();
            motion.connect_enter(move |_, _, _| {
                if let Some(t) = this.upgrade() {
                    t.preview_hover.set(true);
                    t.update_preview();
                }
            });
            let this = Rc::downgrade(&tab);
            motion.connect_leave(move |_| {
                if let Some(t) = this.upgrade() {
                    t.preview_hover.set(false);
                    *t.hover_path.borrow_mut() = None;
                    t.update_preview();
                }
            });
            let this = Rc::downgrade(&tab);
            let cr = content_row.clone();
            motion.connect_motion(move |_, x, y| {
                let Some(t) = this.upgrade() else { return };
                let Some(w) = cr.pick(x, y, gtk4::PickFlags::DEFAULT) else {
                    return;
                };
                let picked = w.clone();
                let mut cur = Some(w);
                let mut found: Option<PathBuf> = None;
                while let Some(widget) = cur {
                    let name = widget.widget_name().to_string();
                    if let Some(p) = name.strip_prefix("raja-idx-") {
                        if let Ok(pos) = p.parse::<usize>() {
                            let entries = t.shared.entries.borrow();
                            if let Some(e) = entries.get(pos) {
                                found = Some(e.path.clone());
                            }
                        }
                        break;
                    } else if let Some(p) = name.strip_prefix("path:") {
                        found = Some(PathBuf::from(p));
                        break;
                    }
                    cur = widget.parent();
                }
                // If the hovered item sits on the right half, dock the
                // preview on the left (and vice versa) so it never appears
                // under the pointer.
                if found.is_some() {
                    if let Some((wx, _)) = picked.translate_coordinates(&cr, 0.0, 0.0) {
                        let item_right = wx + picked.width() as f64 / 2.0
                            > cr.width() as f64 / 2.0;
                        if t.preview_right.replace(item_right) != item_right {
                            t.preview_reveal.set_halign(if item_right {
                                gtk4::Align::Start
                            } else {
                                gtk4::Align::End
                            });
                        }
                    }
                }
                let mut hp = t.hover_path.borrow_mut();
                if *hp != found {
                    *hp = found;
                    drop(hp);
                    t.update_preview();
                }
            });
            content_row.add_controller(motion);
        }

        {
            let this = Rc::downgrade(&tab);
            close.connect_clicked(move |_| {
                if let (Some(w), Some(t)) = (this.upgrade().and_then(|t| t.window.upgrade()), this.upgrade()) {
                    w.close_tab(&t);
                }
            });
        }

        tab.setup_signals();
        tab.setup_context_menus();
        tab.apply_prefs();
        tab.rebuild_devices_view();
        tab.attach_drop_target(tab.grid_view.upcast_ref());
        tab.attach_drop_target(tab.list_box.upcast_ref());
        tab
    }

    // ================= window callbacks =================

    fn toast(&self, msg: &str) {
        if let Some(w) = self.window.upgrade() {
            w.toast(msg);
        }
    }

    fn notify_window(&self) {
        if let Some(w) = self.window.upgrade() {
            w.on_tab_changed();
        }
    }

    fn refresh_devices(self: &Rc<Self>) {
        self.rebuild_devices_view();
        if let Some(w) = self.window.upgrade() {
            w.refresh_devices_sidebar();
        }
    }

    // ================= accessors used by the window =================

    pub(crate) fn current_dir(&self) -> PathBuf {
        self.shared.current_dir.borrow().clone()
    }

    pub(crate) fn history_state(&self) -> (usize, usize) {
        (self.shared.history_pos.get(), self.shared.history.borrow().len())
    }

    pub(crate) fn view_mode(&self) -> ViewMode {
        self.shared.config.borrow().view_mode
    }

    /// Keyboard zoom (Ctrl +/-): adjust icon size by `delta` px.
    pub(crate) fn zoom_by(self: &Rc<Self>, delta: i32) {
        zoom_icons(&self.shared.config, &self.grid_items, delta);
        self.save_config_quiet();
    }

    /// Ctrl+0: back to the icon_size preset from Preferences.
    pub(crate) fn zoom_reset(self: &Rc<Self>) {
        self.shared.config.borrow_mut().icon_zoom = 0;
        self.rebuild_store();
        self.save_config_quiet();
    }

    pub(crate) fn search_active(&self) -> bool {
        self.shared.search_active.get()
    }

    pub(crate) fn search_query(&self) -> String {
        self.shared.search_query.borrow().clone()
    }

    // ================= navigation =================

    pub(crate) fn navigate_initial(self: &Rc<Self>, path: PathBuf) {
        let path = path.canonicalize().unwrap_or(path);
        let path = if path.is_dir() {
            path
        } else {
            dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
        };
        *self.shared.current_dir.borrow_mut() = path.clone();
        *self.shared.history.borrow_mut() = vec![path];
        self.shared.history_pos.set(0);
        self.load_current();
        self.update_label();
        self.notify_window();
    }

    pub(crate) fn navigate_to(self: &Rc<Self>, path: PathBuf, record: bool) {
        let path = path.canonicalize().unwrap_or(path);
        if !path.is_dir() {
            return;
        }
        {
            let mut hist = self.shared.history.borrow_mut();
            let pos = self.shared.history_pos.get();
            if record {
                hist.truncate(pos + 1);
                hist.push(path.clone());
                self.shared.history_pos.set(hist.len() - 1);
            }
            *self.shared.current_dir.borrow_mut() = path;
        }
        self.clear_search_state();
        self.load_current();
        self.update_label();
        self.notify_window();
        self.save_config_quiet();
    }

    pub(crate) fn navigate_history(self: &Rc<Self>, forward: bool) {
        let mut hist = self.shared.history.borrow_mut();
        let pos = self.shared.history_pos.get();
        let new_pos = if forward {
            if pos + 1 >= hist.len() {
                return;
            }
            pos + 1
        } else {
            if pos == 0 {
                return;
            }
            pos - 1
        };
        let target = hist[new_pos].clone();
        self.shared.history_pos.set(new_pos);
        *self.shared.current_dir.borrow_mut() = target;
        drop(hist);
        self.clear_search_state();
        self.load_current();
        self.update_label();
        self.notify_window();
    }

    pub(crate) fn go_up(self: &Rc<Self>) {
        let cur = self.current_dir();
        if let Some(parent) = cur.parent() {
            let p = parent.to_path_buf();
            if p != cur {
                self.navigate_to(p, true);
            }
        }
    }

    pub(crate) fn refresh(self: &Rc<Self>) {
        self.load_current();
        self.refresh_devices();
    }

    fn update_label(&self) {
        let cur = self.shared.current_dir.borrow();
        let name = cur
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "/".to_string());
        self.label.set_text(&name);
        self.tab_label.set_tooltip_text(Some(&cur.to_string_lossy()));
    }

    fn clear_search_state(&self) {
        self.shared.search_active.set(false);
        *self.shared.search_query.borrow_mut() = String::new();
        self.search_bar.set_reveal_child(false);
        self.search_entry.set_text("");
    }

    fn load_current(&self) {
        let dir = self.shared.current_dir.borrow().clone();
        let show_hidden = self.shared.config.borrow().show_hidden;
        self.status_label.set_text(&i18n::t("status.loading"));

        let entries = match model::list_dir(&dir, show_hidden) {
            Ok(mut e) => {
                self.sort_entries(&mut e);
                e
            }
            Err(_) => {
                self.toast(&i18n::t("error.no_such_dir"));
                Vec::new()
            }
        };

        self.shared.entries.replace(entries);
        self.rebuild_store();
        self.rebuild_list_box();
        self.update_status();
    }

    fn sort_entries(&self, entries: &mut Vec<FileEntry>) {
        let cfg = self.shared.config.borrow();
        entries.sort_by(|a, b| {
            compare_entries(a, b, cfg.sort_key, cfg.sort_ascending, cfg.folders_first)
        });
    }

    fn rebuild_store(&self) {
        self.grid_items.borrow_mut().clear();
        self.store.remove_all();
        for e in self.shared.entries.borrow().iter() {
            self.store
                .append(&gtk4::StringObject::new(&e.path.to_string_lossy()));
        }
        self.selection.unselect_all();
    }

    fn rebuild_list_box(&self) {
        while let Some(row) = self.list_box.first_child() {
            self.list_box.remove(&row);
        }
        for e in self.shared.entries.borrow().iter() {
            let row = self.make_list_row(e);
            self.list_box.append(&row);
        }
    }

    fn make_list_row(&self, e: &FileEntry) -> gtk4::ListBoxRow {
        let grid = gtk4::Grid::new();
        grid.set_column_spacing(10);
        grid.set_margin_start(8);
        grid.set_margin_end(8);
        grid.set_margin_top(4);
        grid.set_margin_bottom(4);

        let img = gtk4::Image::builder().pixel_size(20).build();
        img.set_halign(gtk4::Align::Center);
        img.set_valign(gtk4::Align::Center);
        if let Some(icon) = &e.icon {
            img.set_from_gicon(icon);
        } else {
            img.set_icon_name(Some(if e.is_dir { "folder" } else { "text-x-generic" }));
        }
        grid.attach(&img, 0, 0, 1, 1);

        let name = gtk4::Label::new(Some(e.name.as_str()));
        name.set_widget_name("rowname");
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        grid.attach(&name, 1, 0, 1, 1);

        let size_text = if e.is_dir {
            "—".to_string()
        } else {
            model::format_size(e.size)
        };
        let size = gtk4::Label::new(Some(size_text.as_str()));
        size.set_width_chars(8);
        size.add_css_class("dim-label");
        grid.attach(&size, 2, 0, 1, 1);

        let date = gtk4::Label::new(Some(model::format_date(e.modified).as_str()));
        date.set_width_chars(18);
        date.add_css_class("dim-label");
        grid.attach(&date, 3, 0, 1, 1);

        let ftype = gtk4::Label::new(Some(e.file_type.as_str()));
        ftype.set_width_chars(14);
        ftype.add_css_class("dim-label");
        ftype.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        grid.attach(&ftype, 4, 0, 1, 1);

        let row = gtk4::ListBoxRow::new();
        row.set_child(Some(&grid));
        row.set_tooltip_text(Some(&*e.path.to_string_lossy()));
        row.set_widget_name(&format!("path:{}", e.path.display()));
        let w: &gtk4::Widget = row.upcast_ref();
        attach_drag_source(w, e.path.clone(), &self.shared);
        row
    }

    fn update_status(&self) {
        let n = self.shared.entries.borrow().len();
        let items = i18n::tf("status.items", &[&n.to_string()]);
        let dir = self.shared.current_dir.borrow().clone();
        let mut space = String::new();
        if let Ok(stat) = gio::File::for_path(&dir).query_filesystem_info(
            "filesystem::free,filesystem::size",
            None::<&gio::Cancellable>,
        ) {
            let free = stat.attribute_uint64("filesystem::free");
            let size = stat.attribute_uint64("filesystem::size");
            space = i18n::tf(
                "status.free_space",
                &[&model::format_size(free), &model::format_size(size)],
            );
        }
        self.status_label.set_text(&items);
        self.status_space_label.set_text(&space);
        self.update_selection_status();
    }

    fn update_selection_status(&self) {
        let count = self.selected_count();
        let text = if count > 0 {
            i18n::tf("status.selected", &[&count.to_string()])
        } else {
            String::new()
        };
        self.status_sel_label.set_text(&text);
        self.update_preview();
    }

    fn is_image_file(e: &FileEntry) -> bool {
        if e.file_type.starts_with("image/") {
            return true;
        }
        matches!(
            e.path
                .extension()
                .map(|x| x.to_string_lossy().to_lowercase())
                .as_deref(),
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff")
        )
    }

    fn update_preview(&self) {
        let path = self.hover_path.borrow().clone();
        let is_img = path
            .as_ref()
            .map(|p| Self::is_image_path(p))
            .unwrap_or(false);
        let show = self.shared.config.borrow().preview_images
            && !self.preview_hidden.get()
            && self.preview_hover.get()
            && is_img;
        if show {
            let p = path.unwrap();
            self.preview_name.set_text(
                p.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .as_deref()
                    .unwrap_or(""),
            );
            match gdk4::Texture::from_filename(&p) {
                Ok(tex) => self.preview_image.set_paintable(Some(&tex)),
                Err(_) => self.preview_image.set_paintable(None::<&gdk4::Paintable>),
            }
            self.preview_reveal.set_visible(true);
            self.preview_reveal.set_reveal_child(true);
        } else {
            self.preview_image.set_paintable(None::<&gdk4::Paintable>);
            self.preview_reveal.set_reveal_child(false);
            self.preview_reveal.set_visible(false);
        }
    }

    fn is_image_path(p: &Path) -> bool {
        matches!(
            p.extension()
                .map(|x| x.to_string_lossy().to_lowercase())
                .as_deref(),
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff")
        )
    }

    /// Type-to-select entry point (called by the window-level key handler).
    /// Returns true when a matching entry was selected.
    pub(crate) fn type_key(&self, ch: char) -> bool {
        if self.search_entry.has_focus() {
            return false;
        }
        let now = std::time::Instant::now();
        let mut b = self.type_buf.borrow_mut();
        if now.duration_since(self.type_last.get()) > Duration::from_secs(1) {
            b.clear();
        }
        self.type_last.set(now);
        b.extend(ch.to_lowercase());
        let needle = b.clone();
        drop(b);
        self.type_hint.set_text(&needle);
        self.type_hint.set_visible(true);
        let hint = self.type_hint.clone();
        glib::timeout_add_local_once(Duration::from_millis(1600), move || {
            hint.set_visible(false);
        });
        let entries = self.shared.entries.borrow();
        let Some(pos) = entries
            .iter()
            .position(|e| e.name.to_lowercase().starts_with(needle.as_str()))
        else {
            return false;
        };
        drop(entries);
        let pos = pos as u32;
        if self.is_list_mode() {
            if let Some(row) = self.list_box.row_at_index(pos as i32) {
                self.list_box.select_row(Some(&row));
            }
        } else {
            self.selection.select_item(pos, true);
        }
        true
    }

    /// Toggle the preview pane on/off for this tab (session-only).
    pub(crate) fn toggle_preview(self: &Rc<Self>) {
        self.preview_hidden.set(!self.preview_hidden.get());
        self.update_preview();
    }

    fn is_list_mode(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("list")
    }

    fn selected_count(&self) -> usize {
        if self.is_list_mode() {
            self.list_box.selected_rows().len()
        } else {
            self.selection.selection().size() as usize
        }
    }

    pub(crate) fn selected_paths(&self) -> Vec<PathBuf> {
        let entries = self.shared.entries.borrow();
        let mut paths = Vec::new();
        if self.is_list_mode() {
            for row in self.list_box.selected_rows() {
                let idx = row.index();
                if let Some(e) = entries.get(idx as usize) {
                    paths.push(e.path.clone());
                }
            }
        } else {
            let b = self.selection.selection();
            let n = b.size();
            for i in 0..n {
                let pos = b.nth(i as u32);
                if let Some(e) = entries.get(pos as usize) {
                    paths.push(e.path.clone());
                }
            }
        }
        paths
    }

    fn selected_entries(&self) -> Vec<FileEntry> {
        let entries = self.shared.entries.borrow();
        self.selected_paths()
            .iter()
            .filter_map(|p| entries.iter().find(|e| &e.path == p).cloned())
            .collect()
    }

    // ================= view mode =================

    fn stack_child_for(mode: ViewMode) -> &'static str {
        match mode {
            ViewMode::List => "list",
            ViewMode::Devices => "devices",
            _ => "icons",
        }
    }

    pub(crate) fn apply_view_mode(&self) {
        let mode = self.shared.config.borrow().view_mode;
        self.stack.set_visible_child_name(Self::stack_child_for(mode));
    }

    pub(crate) fn set_view_mode(&self, mode: ViewMode) {
        self.shared.config.borrow_mut().view_mode = mode;
        self.stack.set_visible_child_name(Self::stack_child_for(mode));
        self.rebuild_store();
        self.rebuild_list_box();
        self.update_selection_status();
        self.save_config_quiet();
    }

    pub(crate) fn toggle_view_mode(&self) {
        let next = match self.view_mode() {
            ViewMode::Icons => ViewMode::Compact,
            ViewMode::Compact => ViewMode::List,
            ViewMode::List => ViewMode::Icons,
            ViewMode::Devices => ViewMode::Icons,
        };
        self.set_view_mode(next);
    }

    /// Apply view-related preferences (items per row, single click).
    pub(crate) fn apply_prefs(&self) {
        let cfg = self.shared.config.borrow();
        if cfg.grid_columns > 0 {
            let n = cfg.grid_columns.clamp(2, 24) as u32;
            self.grid_view.set_min_columns(n);
            self.grid_view.set_max_columns(n);
        } else {
            self.grid_view.set_min_columns(2);
            self.grid_view.set_max_columns(14);
        }
        self.list_box
            .set_activate_on_single_click(cfg.single_click);
        self.grid_view
            .set_single_click_activate(cfg.single_click);
    }

    // ================= drag & drop =================

    /// Accept drops of `text/uri-list` on a view; files are moved into the
    /// tab's current directory.
    pub(crate) fn attach_drop_target(self: &Rc<Self>, widget: &gtk4::Widget) {
        let dt = gtk4::DropTarget::new(
            glib::types::Type::STRING,
            gdk4::DragAction::MOVE | gdk4::DragAction::COPY,
        );
        let weak = Rc::downgrade(self);
        dt.connect_drop(move |_, value, _, _| {
            let Some(tab) = weak.upgrade() else {
                return false;
            };
            let text = value.get::<String>().unwrap_or_default();
            let paths = parse_drop_paths(&text);
            if paths.is_empty() {
                return false;
            }
            // Drops coming from the other pane ask copy-or-move; drops
            // from anywhere else (including this pane) move directly.
            let from_other_pane = tab
                .window
                .upgrade()
                .and_then(|w| w.drag_source_pane.get())
                .map(|p| p != tab.shared.pane_index)
                .unwrap_or(false);
            if from_other_pane {
                tab.ask_main_drop(paths);
            } else {
                let dest = tab.current_dir();
                tab.move_entries_to(paths, dest);
            }
            true
        });
        widget.add_controller(dt);
    }

    /// Drop onto the main view coming from the split pane: ask whether
    /// to copy or move into the current directory.
    pub(crate) fn ask_main_drop(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let win = self.window.upgrade().map(|w| w.window.clone());
        let this = Rc::clone(self);
        let this2 = Rc::clone(self);
        drop_choice_dialog(
            paths,
            win.as_ref(),
            Rc::new(move |p| {
                let dest = this.current_dir();
                this.move_entries_to(p, dest);
            }),
            Rc::new(move |p| {
                let dir = this2.current_dir();
                for src in &p {
                    let _ = model::copy_recursive(src, &dir);
                }
                this2.refresh();
            }),
        );
    }

    /// Move (or copy across filesystems) `sources` into `dest`.
    pub(crate) fn move_entries_to(self: &Rc<Self>, sources: Vec<PathBuf>, dest: PathBuf) {
        if dest.as_os_str().is_empty() {
            return;
        }
        let mut moved = 0usize;
        let mut failed = 0usize;
        for src in sources {
            if src == dest || dest.starts_with(&src) {
                failed += 1;
                continue;
            }
            let Some(name) = src.file_name().map(|n| n.to_os_string()) else {
                continue;
            };
            let target = dest.join(&name);
            if target.exists() {
                failed += 1;
                continue;
            }
            let ok = match std::fs::rename(&src, &target) {
                Ok(()) => true,
                Err(_) => {
                    if copy_path_recursive(&src, &target).is_ok() {
                        if src.is_dir() {
                            std::fs::remove_dir_all(&src).is_ok()
                        } else {
                            std::fs::remove_file(&src).is_ok()
                        }
                    } else {
                        false
                    }
                }
            };
            if ok {
                moved += 1;
            } else {
                failed += 1;
            }
        }
        if moved > 0 {
            self.toast(&i18n::tf("msg.moved", &[&moved.to_string()]));
        }
        if failed > 0 {
            self.toast(&i18n::tf("msg.move_failed", &[&failed.to_string()]));
        }
        self.refresh();
        self.notify_window();
    }

    pub(crate) fn toggle_hidden(self: &Rc<Self>) {
        let mut cfg = self.shared.config.borrow_mut();
        cfg.show_hidden = !cfg.show_hidden;
        drop(cfg);
        self.refresh();
        self.save_config_quiet();
    }

    // ================= file actions =================

    fn open_entry(self: &Rc<Self>, entry: &FileEntry) {
        if entry.is_dir {
            self.navigate_to(entry.path.clone(), true);
        } else if let Err(e) = model::open_path(&entry.path) {
            let msg = e.to_string();
            self.toast(&format!("{}: {}", i18n::t("error.generic"), msg));
        }
    }

    fn activate_position(self: &Rc<Self>, position: u32) {
        let e = {
            let entries = self.shared.entries.borrow();
            entries.get(position as usize).cloned()
        };
        if let Some(e) = e {
            self.open_entry(&e);
        }
    }

    pub(crate) fn activate_list_row(self: &Rc<Self>, row: &gtk4::ListBoxRow) {
        let idx = row.index();
        let e = {
            let entries = self.shared.entries.borrow();
            entries.get(idx as usize).cloned()
        };
        if let Some(e) = e {
            self.open_entry(&e);
        }
    }

    pub(crate) fn open_selected(self: &Rc<Self>) {
        let entries = self.selected_entries();
        for e in entries {
            self.open_entry(&e);
        }
    }

    /// Open the selected directories (or the current folder) in a new tab.
    pub(crate) fn open_in_new_tab(self: &Rc<Self>) {
        let entries = self.selected_entries();
        let pane = self.shared.pane_index;
        let mut opened = false;
        for e in entries.iter().filter(|e| e.is_dir) {
            if let Some(w) = self.window.upgrade() {
                w.create_tab_in(pane, e.path.clone());
                opened = true;
            }
        }
        if !opened {
            if let Some(w) = self.window.upgrade() {
                w.create_tab_in(pane, self.current_dir());
            }
        }
    }

    /// Open a terminal emulator in the selected directory (or current folder).
    pub(crate) fn open_terminal(self: &Rc<Self>) {
        let dir = self
            .selected_entries()
            .iter()
            .find(|e| e.is_dir)
            .map(|e| e.path.clone())
            .unwrap_or_else(|| self.current_dir());
        match launch_terminal(&dir) {
            Ok(()) => {}
            Err(e) => self.toast(&format!("{}: {}", i18n::t("error.generic"), e)),
        }
    }

    /// Open a terminal emulator in an explicit directory.
    pub(crate) fn open_terminal_in(&self, dir: PathBuf) {
        match launch_terminal(&dir) {
            Ok(()) => {}
            Err(e) => self.toast(&format!("{}: {}", i18n::t("error.generic"), e)),
        }
    }

    /// Unmount a network/removable mount point (gio mount -u).
    pub(crate) fn eject_path(self: &Rc<Self>, path: PathBuf) {
        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        std::thread::spawn(move || {
            let _ = tx.send(devices::unmount_path(&path));
        });
        let this = Rc::clone(self);
        glib::timeout_add_local(Duration::from_millis(120), move || {
            match rx.try_recv() {
                Ok(Ok(())) => {
                    this.toast(&i18n::t("msg.unmounted_noparam"));
                    this.refresh();
                    this.refresh_devices();
                    glib::ControlFlow::Break
                }
                Ok(Err(e)) => {
                    this.toast(&e);
                    glib::ControlFlow::Break
                }
                Err(_) => glib::ControlFlow::Continue,
            }
        });
    }

    /// First selected path that looks like a removable/network mount point.
    pub(crate) fn selected_ejectable_path(&self) -> Option<PathBuf> {
        self.selected_entries()
            .iter()
            .map(|e| e.path.clone())
            .find(|p| is_ejectable_mount(p))
    }

    fn prompt_text(
        self: &Rc<Self>,
        title: &str,
        placeholder: &str,
        initial: &str,
        password: bool,
        on_ok: Rc<dyn Fn(&Rc<Self>, String)>,
    ) {
        let win = self.window.upgrade().map(|w| w.window.clone());
        let dialog = dialog(title, 380, win.as_ref());
        let content = dialog.content_area();
        let entry = gtk4::Entry::builder()
            .placeholder_text(placeholder)
            .text(initial)
            .build();
        if password {
            entry.set_visibility(false);
            entry.set_input_purpose(gtk4::InputPurpose::Password);
        }
        entry.set_margin_start(12);
        entry.set_margin_end(12);
        entry.set_margin_top(12);
        content.append(&entry);
        dialog.add_button(&i18n::t("dialog.cancel"), gtk4::ResponseType::Cancel);
        dialog.add_button(&i18n::t("dialog.confirm"), gtk4::ResponseType::Ok);
        dialog.set_default_response(gtk4::ResponseType::Ok);

        let this = Rc::clone(self);
        dialog.connect_response(move |dlg, resp| {
            if resp == gtk4::ResponseType::Ok {
                let text = entry.text().to_string();
                on_ok(&this, text);
            }
            dlg.close();
        });
        dialog.present();
    }

    fn unique_child_name(&self, dir: &Path, base: &str, is_dir: bool) -> PathBuf {
        let mut candidate = dir.join(base);
        if !candidate.exists() {
            return candidate;
        }
        let (stem, ext) = if is_dir {
            (base.to_string(), String::new())
        } else {
            let p = Path::new(base);
            (
                p.file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| base.to_string()),
                p.extension()
                    .map(|e| format!(".{}", e.to_string_lossy()))
                    .unwrap_or_default(),
            )
        };
        for i in 1..1000 {
            let name = format!("{} {}{}", stem, i, ext);
            candidate = dir.join(&name);
            if !candidate.exists() {
                return candidate;
            }
        }
        candidate
    }

    pub(crate) fn new_folder(self: &Rc<Self>) {
        let dir = self.current_dir();
        self.prompt_text(
            &i18n::t("dialog.new_folder"),
            &i18n::t("dialog.folder_name"),
            "",
            false,
            Rc::new(move |this, name| {
                if name.trim().is_empty() {
                    return;
                }
                let target = this.unique_child_name(&dir, name.trim(), true);
                match std::fs::create_dir_all(&target) {
                    Ok(()) => this.refresh(),
                    Err(e) => this.toast(&e.to_string()),
                }
            }),
        );
    }

    pub(crate) fn new_file(self: &Rc<Self>) {
        let dir = self.current_dir();
        self.prompt_text(
            &i18n::t("dialog.new_file"),
            &i18n::t("dialog.file_name"),
            "",
            false,
            Rc::new(move |this, name| {
                if name.trim().is_empty() {
                    return;
                }
                let target = this.unique_child_name(&dir, name.trim(), false);
                match std::fs::File::create(&target) {
                    Ok(_) => this.refresh(),
                    Err(e) => this.toast(&e.to_string()),
                }
            }),
        );
    }

    fn selected_position(&self) -> Option<u32> {
        if self.is_list_mode() {
            self.list_box
                .selected_rows()
                .first()
                .map(|r| r.index() as u32)
        } else {
            let b = self.selection.selection();
            if b.size() > 0 {
                Some(b.nth(0))
            } else {
                None
            }
        }
    }

    /// Widget representing the item at `pos` (list row or grid item box).
    fn item_widget_for_pos(&self, pos: u32) -> Option<gtk4::Widget> {
        if self.is_list_mode() {
            return self
                .list_box
                .row_at_index(pos as i32)
                .map(|r| r.upcast());
        }
        let grid = self.grid_view.upcast_ref::<gtk4::Widget>();
        self.grid_items
            .borrow()
            .get(&pos)
            .and_then(|w| w.upgrade())
            .filter(|w| {
                w.widget_name() == format!("raja-idx-{}", pos) && w.is_ancestor(grid)
            })
    }

    /// Inline rename: the file name is replaced in place by an entry, like
    /// Thunar/XFCE file managers. Enter commits, Esc or focus-out cancels.
    /// Returns false when the item widget can't be located (caller falls
    /// back to the dialog).
    fn try_inline_rename(self: &Rc<Self>, src: &Path) -> bool {
        let Some(pos) = self.selected_position() else {
            return false;
        };
        let old = src
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let entry = gtk4::Entry::new();
        entry.set_text(&old);
        entry.set_hexpand(true);

        // Hide the name label and put the entry in its place; `restore`
        // puts everything back on cancel.
        let restore: Rc<dyn Fn()> = if self.is_list_mode() {
            let Some(row) = self.list_box.row_at_index(pos as i32) else {
                return false;
            };
            let Some(grid) = row
                .child()
                .and_then(|w| w.downcast::<gtk4::Grid>().ok())
            else {
                return false;
            };
            let mut c = grid.first_child();
            let mut name_lbl = None;
            while let Some(w) = c {
                if w.widget_name() == "rowname" {
                    name_lbl = w.downcast::<gtk4::Label>().ok();
                    break;
                }
                c = w.next_sibling();
            }
            let Some(name) = name_lbl else { return false };
            name.unparent();
            grid.attach(&entry, 1, 0, 1, 1);
            let g = grid.clone();
            let n = name.clone();
            let e = entry.clone();
            Rc::new(move || {
                e.unparent();
                g.attach(&n, 1, 0, 1, 1);
            })
        } else {
            let Some(box_) = self
                .item_widget_for_pos(pos)
                .and_then(|w| w.downcast::<gtk4::Box>().ok())
            else {
                return false;
            };
            let Some(label) = box_
                .last_child()
                .and_then(|w| w.downcast::<gtk4::Label>().ok())
            else {
                return false;
            };
            label.set_visible(false);
            box_.append(&entry);
            let b = box_.clone();
            let l = label.clone();
            let e = entry.clone();
            Rc::new(move || {
                b.remove(&e);
                l.set_visible(true);
            })
        };

        let done = Rc::new(Cell::new(false));
        let this = Rc::clone(self);
        let src2 = src.to_path_buf();
        let old2 = old.clone();
        let cancel = {
            let done = Rc::clone(&done);
            let restore = Rc::clone(&restore);
            Rc::new(move || {
                if !done.replace(true) {
                    restore();
                }
            }) as Rc<dyn Fn()>
        };
        {
            let restore_a = Rc::clone(&restore);
            entry.connect_activate(move |e| {
                if done.get() {
                    return;
                }
                done.set(true);
                let name = e.text().trim().to_string();
                if !name.is_empty() && name != old2 {
                    match model::rename_path(&src2, &name) {
                        Ok(_) => this.refresh(),
                        Err(err) => {
                            this.toast(&err.to_string());
                            restore_a();
                        }
                    }
                } else {
                    restore_a();
                }
            });
        }
        {
            let cancel = Rc::clone(&cancel);
            let was_focus = Cell::new(false);
            entry.connect_notify_local(Some("has-focus"), move |e, _| {
                if e.has_focus() {
                    was_focus.set(true);
                } else if was_focus.get() {
                    // Only cancel on focus loss after the entry actually
                    // received focus once (avoids cancelling before the
                    // widget is mapped, which made F2 appear to do nothing).
                    cancel();
                }
            });
        }
        {
            let cancel = Rc::clone(&cancel);
            let key = gtk4::EventControllerKey::new();
            key.connect_key_pressed(move |_, keyval, _, _| {
                if keyval == gdk4::Key::Escape {
                    cancel();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            entry.add_controller(key);
        }

        // Focus after the widget is mapped, otherwise grab_focus can fail
        // silently and the entry never appears interactive.
        let entry_f = entry.clone();
        glib::idle_add_local_once(move || {
            entry_f.grab_focus();
            entry_f.select_region(0, -1);
        });
        true
    }

    pub(crate) fn rename_selected(self: &Rc<Self>) {
        let paths = self.selected_paths();
        if paths.len() != 1 {
            return;
        }
        let src = paths[0].clone();
        if self.try_inline_rename(&src) {
            return;
        }
        let old_name = src
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let old_name2 = old_name.clone();
        self.prompt_text(
            &i18n::t("dialog.rename"),
            &i18n::t("dialog.new_name"),
            &old_name,
            false,
            Rc::new(move |this, name| {
                let name = name.trim();
                if name.is_empty() || name == old_name2 {
                    return;
                }
                match model::rename_path(&src, name) {
                    Ok(_) => this.refresh(),
                    Err(e) => this.toast(&e.to_string()),
                }
            }),
        );
    }

    pub(crate) fn trash_selected(self: &Rc<Self>) {
        let paths = self.selected_paths();
        let mut ok = 0;
        for p in &paths {
            if model::trash_path(p).is_ok() {
                ok += 1;
            }
        }
        if ok > 0 {
            self.toast(&i18n::t("msg.deleted"));
            self.refresh();
        } else {
            self.toast(&i18n::t("msg.cannot_trash"));
        }
    }

    pub(crate) fn permanent_delete_selected(self: &Rc<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        self.permanent_delete_paths(paths);
    }

    /// Confirmation + deletion for an explicit path list (used by both
    /// the main view and the split pane).
    fn permanent_delete_paths(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let win = self.window.upgrade().map(|w| w.window.clone());
        let dlg = dialog(&i18n::t("action.delete_permanent"), 380, win.as_ref());
        let body = gtk4::Label::new(Some(&i18n::tf(
            "msg.delete_permanent_confirm",
            &[&paths.len().to_string()],
        )));
        body.set_wrap(true);
        body.set_margin_start(16);
        body.set_margin_end(16);
        body.set_margin_top(16);
        dlg.content_area().append(&body);
        dlg.add_button(&i18n::t("dialog.cancel"), gtk4::ResponseType::Cancel);
        let yes = dlg.add_button(&i18n::t("dialog.yes"), gtk4::ResponseType::Ok);
        yes.add_css_class("destructive-action");

        let this = Rc::clone(self);
        dlg.connect_response(move |d, resp| {
            if resp == gtk4::ResponseType::Ok {
                let mut ok = 0;
                for p in &paths {
                    let r = if p.is_dir() {
                        std::fs::remove_dir_all(p)
                    } else {
                        std::fs::remove_file(p)
                    };
                    if r.is_ok() {
                        ok += 1;
                    }
                }
                if ok > 0 {
                    this.toast(&i18n::tf("msg.deleted_permanent", &[&ok.to_string()]));
                    this.refresh();
                } else {
                    this.toast(&i18n::t("msg.cannot_trash"));
                }
            }
            d.close();
        });
        dlg.present();
    }

    pub(crate) fn copy_selected(&self, cut: bool) {
        let paths: Vec<PathBuf> = self
            .selected_paths()
            .into_iter()
            .filter(|p| p != &PathBuf::from(".."))
            .collect();
        if paths.is_empty() {
            return;
        }
        *self.shared.clipboard.borrow_mut() = Some((paths, cut));
        self.toast(&i18n::t(if cut { "action.cut" } else { "action.copy" }));
    }

    pub(crate) fn paste(self: &Rc<Self>) {
        let dir = self.current_dir();
        let clip = self.shared.clipboard.borrow().clone();
        let Some((paths, cut)) = clip else { return };
        let mut done = 0;
        let mut failed = Vec::new();
        for src in &paths {
            match model::copy_recursive(src, &dir) {
                Ok(()) => {
                    done += 1;
                    if cut {
                        let _ = model::trash_path(src);
                    }
                }
                Err(_) => failed.push(src.display().to_string()),
            }
        }
        if done > 0 {
            self.toast(&i18n::tf("msg.pasted", &[&done.to_string()]));
            self.refresh();
        }
        for f in failed {
            self.toast(&i18n::tf("msg.copy_failed", &[&f]));
        }
        if cut {
            *self.shared.clipboard.borrow_mut() = None;
        }
    }

    pub(crate) fn select_all(&self) {
        if self.is_list_mode() {
            self.list_box.select_all();
        } else {
            self.selection.select_all();
        }
        self.update_selection_status();
    }

    pub(crate) fn properties(&self) {
        let entries = self.selected_entries();
        let entry = if entries.len() == 1 {
            entries[0].clone()
        } else {
            let dir = self.current_dir();
            FileEntry {
                path: dir.clone(),
                name: dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| dir.display().to_string()),
                is_dir: true,
                is_symlink: false,
                size: 0,
                modified: None,
                file_type: "inode/directory".into(),
                icon: None,
                hidden: false,
            }
        };
        let win = self.window.upgrade().map(|w| w.window.clone());
        let dialog = dialog(&i18n::t("dialog.properties"), 420, win.as_ref());
        let content = dialog.content_area();
        let grid = gtk4::Grid::new();
        grid.set_row_spacing(8);
        grid.set_column_spacing(16);
        grid.set_margin_start(16);
        grid.set_margin_end(16);
        grid.set_margin_top(16);
        grid.set_margin_bottom(16);

        let mut r = 0;
        let mut add_row = |grid: &gtk4::Grid, r: &mut i32, k: &str, v: &str| {
            let kl = gtk4::Label::new(Some(k));
            kl.set_xalign(0.0);
            kl.add_css_class("dim-label");
            let vl = gtk4::Label::new(Some(v));
            vl.set_xalign(0.0);
            vl.set_selectable(true);
            vl.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
            grid.attach(&kl, 0, *r, 1, 1);
            grid.attach(&vl, 1, *r, 1, 1);
            *r += 1;
        };

        add_row(&grid, &mut r, &i18n::t("dialog.name"), &entry.name);
        add_row(&grid, &mut r, &i18n::t("col.type"), &entry.file_type);
        if !entry.is_dir {
            add_row(&grid, &mut r, &i18n::t("col.size"), &model::format_size(entry.size));
        }
        add_row(
            &grid,
            &mut r,
            &i18n::t("col.modified"),
            &model::format_date(entry.modified),
        );
        add_row(&grid, &mut r, "", &entry.path.display().to_string());

        content.append(&grid);
        dialog.add_button(&i18n::t("dialog.close"), gtk4::ResponseType::Close);
        dialog.present();
    }

    pub(crate) fn toggle_bookmark(self: &Rc<Self>) {
        let cur = self.current_dir();
        let cur_s = cur.to_string_lossy().to_string();
        let mut cfg = self.shared.config.borrow_mut();
        if let Some(pos) = cfg.bookmarks.iter().position(|b| b == &cur_s) {
            cfg.bookmarks.remove(pos);
            self.toast(&i18n::t("action.remove_bookmark"));
        } else {
            cfg.bookmarks.push(cur_s);
            self.toast(&i18n::t("action.add_bookmark"));
        }
        drop(cfg);
        if let Some(w) = self.window.upgrade() {
            w.refresh_bookmarks();
        }
        self.save_config_quiet();
    }

    pub(crate) fn empty_trash(self: &Rc<Self>) {
        let win = self.window.upgrade().map(|w| w.window.clone());
        let dialog = dialog(&i18n::t("action.empty_trash"), 360, win.as_ref());
        let body = gtk4::Label::new(Some(&i18n::t("msg.empty_trash_confirm")));
        body.set_wrap(true);
        body.set_margin_start(16);
        body.set_margin_end(16);
        body.set_margin_top(16);
        dialog.content_area().append(&body);
        dialog.add_button(&i18n::t("dialog.cancel"), gtk4::ResponseType::Cancel);
        let yes = dialog.add_button(&i18n::t("dialog.yes"), gtk4::ResponseType::Ok);
        yes.add_css_class("destructive-action");

        let this = Rc::clone(self);
        dialog.connect_response(move |dlg, resp| {
            if resp == gtk4::ResponseType::Ok {
                let trash = dirs::data_local_dir()
                    .unwrap_or_else(|| PathBuf::from("/tmp"))
                    .join("Trash");
                for sub in ["files", "info"] {
                    let dir = trash.join(sub);
                    if let Ok(rd) = std::fs::read_dir(&dir) {
                        for e in rd.flatten() {
                            let p = e.path();
                            if p.is_dir() {
                                let _ = std::fs::remove_dir_all(&p);
                            } else {
                                let _ = std::fs::remove_file(&p);
                            }
                        }
                    }
                }
                this.toast(&i18n::t("action.empty_trash"));
                this.refresh();
            }
            dlg.close();
        });
        dialog.present();
    }

    pub(crate) fn open_with(&self) {
        let entries = self.selected_entries();
        if entries.is_empty() || entries[0].is_dir {
            return;
        }
        let path = entries[0].path.clone();
        let path_s = path.to_string_lossy().to_string();
        let mime = gio::content_type_guess(Some(Path::new(&path_s)), None::<&[u8]>)
            .0
            .to_string();
        let apps = gio::AppInfo::all_for_type(&mime);
        if apps.is_empty() {
            self.toast(&i18n::t("error.generic"));
            return;
        }
        let win = self.window.upgrade().map(|w| w.window.clone());
        let dialog = dialog(&i18n::t("dialog.open_with"), 360, win.as_ref());
        let content = dialog.content_area();
        let list = gtk4::ListBox::new();
        list.add_css_class("navigation-sidebar");
        list.set_selection_mode(gtk4::SelectionMode::Single);
        for (i, app) in apps.iter().enumerate() {
            let name = app.name().to_string();
            let box_ = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            box_.set_margin_start(10);
            box_.set_margin_end(8);
            box_.set_margin_top(5);
            box_.set_margin_bottom(5);
            let img = gtk4::Image::builder().pixel_size(16).build();
            if let Some(icon) = app.icon() {
                img.set_from_gicon(&icon);
            } else {
                img.set_icon_name(Some("application-x-executable"));
            }
            img.set_valign(gtk4::Align::Center);
            let lbl = gtk4::Label::new(Some(name.as_str()));
            lbl.set_xalign(0.0);
            box_.append(&img);
            box_.append(&lbl);
            let row = gtk4::ListBoxRow::new();
            row.set_child(Some(&box_));
            row.set_widget_name(&format!("app:{}", i));
            list.append(&row);
        }
        content.append(&list);
        dialog.add_button(&i18n::t("dialog.cancel"), gtk4::ResponseType::Cancel);
        dialog.present();
        list.connect_row_activated(move |_, row| {
            let idx: usize = row
                .widget_name()
                .strip_prefix("app:")
                .and_then(|s| s.parse().ok())
                .unwrap_or(usize::MAX);
            if let Some(app) = apps.get(idx) {
                let _ = app.launch(
                    &[gio::File::for_path(&path)],
                    None::<&gio::AppLaunchContext>,
                );
            }
            dialog.close();
        });
    }

    // ================= devices =================

    fn device_icon(kind: &DeviceKind) -> &'static str {
        match kind {
            DeviceKind::Mounted { .. } => "drive-removable-media",
            DeviceKind::Mountable => "drive-removable-media",
            DeviceKind::Encrypted => "changes-prevent",
            DeviceKind::Unmounted => "drive-harddisk",
        }
    }

    fn rebuild_devices_view(self: &Rc<Self>) {
        while let Some(row) = self.devices_view.first_child() {
            self.devices_view.remove(&row);
        }
        let devs = devices::list_all_devices();
        *self.shared.devices_cache.borrow_mut() = devs.clone();

        if devs.is_empty() {
            let row = gtk4::ListBoxRow::new();
            let lbl = gtk4::Label::new(Some(i18n::t("devices.empty").as_str()));
            lbl.add_css_class("dim-label");
            lbl.set_margin_start(12);
            lbl.set_margin_top(12);
            lbl.set_margin_bottom(12);
            row.set_child(Some(&lbl));
            self.devices_view.append(&row);
            return;
        }

        for (i, dev) in devs.iter().enumerate() {
            let row = self.make_device_row(i, dev);
            self.devices_view.append(&row);
        }
    }

    fn make_device_row(self: &Rc<Self>, idx: usize, dev: &Device) -> gtk4::ListBoxRow {
        let grid = gtk4::Grid::new();
        grid.set_column_spacing(12);
        grid.set_row_spacing(2);
        grid.set_margin_start(12);
        grid.set_margin_end(12);
        grid.set_margin_top(8);
        grid.set_margin_bottom(8);

        let img = gtk4::Image::from_icon_name(Self::device_icon(&dev.kind));
        img.set_pixel_size(28);
        img.set_valign(gtk4::Align::Center);
        img.set_halign(gtk4::Align::Center);
        grid.attach(&img, 0, 0, 1, 2);

        let name_lbl = gtk4::Label::new(Some(&dev.name));
        name_lbl.set_xalign(0.0);
        name_lbl.set_halign(gtk4::Align::Start);
        grid.attach(&name_lbl, 1, 0, 1, 1);

        let sub = match &dev.kind {
            DeviceKind::Mounted { path } => {
                format!("{} — {}", i18n::t("action.open"), path.display())
            }
            DeviceKind::Mountable => format!("{} — {}", dev.block_path, i18n::t("action.mount")),
            DeviceKind::Encrypted => format!("{} — {}", dev.block_path, i18n::t("msg.locked")),
            DeviceKind::Unmounted => dev.block_path.clone(),
        };
        let sub_lbl = gtk4::Label::new(Some(&sub));
        sub_lbl.set_xalign(0.0);
        sub_lbl.add_css_class("dim-label");
        sub_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        grid.attach(&sub_lbl, 1, 1, 1, 1);

        let btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        btn_box.set_halign(gtk4::Align::End);
        btn_box.set_valign(gtk4::Align::Center);

        match &dev.kind {
            DeviceKind::Mounted { .. } => {
                let open_btn = gtk4::Button::with_label(&i18n::t("action.open"));
                open_btn.add_css_class("flat");
                open_btn.set_widget_name(&format!("devopen:{}", idx));
                let eject_btn = gtk4::Button::with_label(&i18n::t("action.eject"));
                eject_btn.add_css_class("flat");
                eject_btn.set_widget_name(&format!("deveject:{}", idx));
                btn_box.append(&open_btn);
                btn_box.append(&eject_btn);
                let safe_btn = gtk4::Button::with_label(&i18n::t("action.safe_remove"));
                safe_btn.add_css_class("flat");
                safe_btn.set_widget_name(&format!("devsafe:{}", idx));
                btn_box.append(&safe_btn);
            }
            DeviceKind::Mountable => {
                let m = gtk4::Button::with_label(&i18n::t("action.mount"));
                m.add_css_class("suggested-action");
                m.set_widget_name(&format!("devact:{}", idx));
                btn_box.append(&m);
            }
            DeviceKind::Encrypted => {
                let u = gtk4::Button::with_label(&i18n::t("action.unlock"));
                u.add_css_class("suggested-action");
                u.set_widget_name(&format!("devact:{}", idx));
                btn_box.append(&u);
            }
            DeviceKind::Unmounted => {}
        }
        grid.attach(&btn_box, 2, 0, 1, 2);

        let mut child = btn_box.first_child();
        while let Some(w) = child {
            if let Some(b) = w.downcast_ref::<gtk4::Button>().cloned() {
                let bname = b.widget_name().to_string();
                let this = Rc::clone(self);
                b.connect_clicked(move |_| {
                    let Some((kind, num)) = bname.rsplit_once(':') else {
                        return;
                    };
                    let Ok(i) = num.parse::<usize>() else { return };
                    match kind {
                        "devopen" | "devact" => this.activate_device_view_row(i),
                        "deveject" => this.device_unmount(i),
                        "devsafe" => this.device_safe_remove(i),
                        _ => {}
                    }
                });
            }
            child = w.next_sibling();
        }

        let row = gtk4::ListBoxRow::new();
        row.set_child(Some(&grid));
        row.set_widget_name(&format!("devrow:{}", idx));
        row.set_activatable(true);
        row
    }

    fn device_at(&self, idx: usize) -> Option<Device> {
        self.shared.devices_cache.borrow().get(idx).cloned()
    }

    fn device_index_by_block(&self, block: &str) -> Option<usize> {
        self.shared
            .devices_cache
            .borrow()
            .iter()
            .position(|d| d.block_path == block)
    }

    /// Activate (open/mount/unlock) a device from the sidebar/tree by block path.
    pub(crate) fn activate_device_by_block(self: &Rc<Self>, block: &str) {
        if let Some(idx) = self.device_index_by_block(block) {
            self.activate_device_view_row(idx);
            return;
        }
        // Fallback: resolve via a fresh device list (covers mounts without a
        // block device, e.g. /run/media entries discovered by gio).
        if let Some(dev) = devices::list_devices()
            .into_iter()
            .find(|d| d.block_path == block)
        {
            match &dev.kind {
                DeviceKind::Mounted { path } => self.navigate_to(path.clone(), true),
                DeviceKind::Mountable => self.device_mount(&dev),
                DeviceKind::Encrypted => self.prompt_unlock(&dev),
                DeviceKind::Unmounted => {}
            }
        }
    }

    /// Eject (unmount) a device from the sidebar/tree by block path.
    pub(crate) fn eject_device_by_block(self: &Rc<Self>, block: &str) {
        if let Some(idx) = self.device_index_by_block(block) {
            self.device_unmount(idx);
            return;
        }
        if let Some(dev) = devices::list_devices()
            .into_iter()
            .find(|d| d.block_path == block)
        {
            if let DeviceKind::Mounted { path } = &dev.kind {
                self.eject_path(path.clone());
            }
        }
    }

    /// Safely remove (unmount + power off) a device from the sidebar/tree.
    pub(crate) fn safe_remove_device_by_block(self: &Rc<Self>, block: &str) {
        if let Some(idx) = self.device_index_by_block(block) {
            self.device_safe_remove(idx);
            return;
        }
        if let Some(dev) = devices::list_devices()
            .into_iter()
            .find(|d| d.block_path == block)
        {
            if let DeviceKind::Mounted { path } = &dev.kind {
                self.eject_path(path.clone());
            }
        }
    }

    fn activate_device_view_row(self: &Rc<Self>, idx: usize) {
        let Some(dev) = self.device_at(idx) else { return };
        match &dev.kind {
            DeviceKind::Mounted { path } => self.navigate_to(path.clone(), true),
            DeviceKind::Mountable => self.device_mount(&dev),
            DeviceKind::Encrypted => self.prompt_unlock(&dev),
            DeviceKind::Unmounted => {}
        }
    }

    fn device_mount(self: &Rc<Self>, dev: &Device) {
        let block = dev.block_path.clone();
        let name = dev.name.clone();
        let (tx, rx) = mpsc::channel::<Result<PathBuf, String>>();
        std::thread::spawn(move || {
            let _ = tx.send(devices::mount_device(&block));
        });
        let this = Rc::clone(self);
        glib::timeout_add_local(Duration::from_millis(120), move || {
            match rx.try_recv() {
                Ok(Ok(mp)) => {
                    this.toast(&i18n::tf("msg.mounted", &[&name]));
                    this.refresh_devices();
                    this.navigate_to(mp, true);
                    glib::ControlFlow::Break
                }
                Ok(Err(e)) => {
                    this.toast(&e);
                    glib::ControlFlow::Break
                }
                Err(_) => glib::ControlFlow::Continue,
            }
        });
    }

    fn device_unmount(self: &Rc<Self>, idx: usize) {
        let Some(dev) = self.device_at(idx) else { return };
        let DeviceKind::Mounted { path } = &dev.kind else { return };
        let path = path.clone();
        let name = dev.name.clone();
        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        std::thread::spawn(move || {
            let _ = tx.send(devices::unmount_path(&path));
        });
        let this = Rc::clone(self);
        glib::timeout_add_local(Duration::from_millis(120), move || {
            match rx.try_recv() {
                Ok(Ok(())) => {
                    this.toast(&i18n::tf("msg.unmounted", &[&name]));
                    this.refresh_devices();
                    glib::ControlFlow::Break
                }
                Ok(Err(e)) => {
                    this.toast(&e);
                    glib::ControlFlow::Break
                }
                Err(_) => glib::ControlFlow::Continue,
            }
        });
    }

    fn device_safe_remove(self: &Rc<Self>, idx: usize) {
        let Some(dev) = self.device_at(idx) else { return };
        let block = dev.block_path.clone();
        let name = dev.name.clone();
        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        std::thread::spawn(move || {
            let _ = tx.send(devices::safely_remove(&block));
        });
        let this = Rc::clone(self);
        glib::timeout_add_local(Duration::from_millis(120), move || {
            match rx.try_recv() {
                Ok(Ok(())) => {
                    this.toast(&i18n::t("msg.safe_removed"));
                    let _ = &name;
                    this.refresh_devices();
                    glib::ControlFlow::Break
                }
                Ok(Err(e)) => {
                    this.toast(&e);
                    glib::ControlFlow::Break
                }
                Err(_) => glib::ControlFlow::Continue,
            }
        });
    }

    fn prompt_unlock(self: &Rc<Self>, dev: &Device) {
        let block = dev.block_path.clone();
        let name = dev.name.clone();
        let (tx, rx) = mpsc::channel::<Result<String, String>>();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));

        self.prompt_text(
            &i18n::t("msg.locked"),
            &format!("{} — {}", name, i18n::t("msg.insert_password")),
            "",
            true,
            Rc::new(move |this, pass| {
                if pass.is_empty() {
                    return;
                }
                let name = name.clone();
                let block = block.clone();
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let r = devices::unlock_device(&block, &pass);
                    let _ = tx.send(r);
                });
                let rx = std::sync::Arc::clone(&rx);
                let this2 = Rc::clone(this);
                glib::timeout_add_local(Duration::from_millis(150), move || {
                    let msg = rx.lock().ok().and_then(|r| r.try_recv().ok());
                    match msg {
                        Some(Ok(cleartext)) => {
                            this2.refresh_devices();
                            if !cleartext.is_empty() {
                                match devices::mount_device(&cleartext) {
                                    Ok(mp) => {
                                        this2.toast(&i18n::tf("msg.mounted", &[&name]));
                                        this2.refresh_devices();
                                        this2.navigate_to(mp, true);
                                    }
                                    Err(e) => this2.toast(&e),
                                }
                            } else {
                                this2.toast(&i18n::tf("msg.mounted", &[&name]));
                                this2.refresh_devices();
                            }
                            glib::ControlFlow::Break
                        }
                        Some(Err(e)) => {
                            this2.toast(&e);
                            glib::ControlFlow::Break
                        }
                        None => glib::ControlFlow::Continue,
                    }
                });
            }),
        );
    }

    // ================= search =================

    pub(crate) fn start_search(&self) {
        self.search_bar.set_reveal_child(true);
        self.search_entry.grab_focus();
    }

    fn clear_search(self: &Rc<Self>) {
        self.clear_search_state();
        self.load_current();
        self.notify_window();
    }

    /// Run a search from arbitrary text (e.g. typed in the location bar).
    pub(crate) fn search_for(self: &Rc<Self>, query: String) {
        self.search_entry.set_text(&query);
        self.search_bar.set_reveal_child(true);
        self.run_search(query);
    }

    fn run_search(self: &Rc<Self>, query: String) {
        if query.trim().is_empty() {
            self.clear_search();
            return;
        }
        let root = self.current_dir();
        let show_hidden = self.shared.config.borrow().show_hidden;
        *self.shared.search_query.borrow_mut() = query.clone();
        self.shared.search_active.set(true);
        self.status_label.set_text(&i18n::t("status.searching"));
        self.notify_window();

        let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
        let q = query.clone();
        std::thread::spawn(move || {
            let results = model::search_dir(&root, &q, show_hidden, 500);
            let paths: Vec<PathBuf> = results.into_iter().map(|e| e.path).collect();
            let _ = tx.send(paths);
        });

        let this = Rc::clone(self);
        glib::timeout_add_local(Duration::from_millis(120), move || {
            match rx.try_recv() {
                Ok(paths) => {
                    let mut entries = Vec::new();
                    for p in paths {
                        if let Some(e) =
                            model::entry_from_file(&gio::File::for_path(&p), show_hidden)
                        {
                            entries.push(e);
                        }
                    }
                    let n = entries.len();
                    this.sort_entries(&mut entries);
                    this.shared.entries.replace(entries);
                    this.rebuild_store();
                    this.rebuild_list_box();
                    this.status_label.set_text(&i18n::tf(
                        "status.search_results",
                        &[&n.to_string(), &query],
                    ));
                    this.update_selection_status();
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
            }
        });
    }

    // ================= config =================

    fn save_config_quiet(&self) {
        let mut cfg = self.shared.config.borrow().clone();
        cfg.last_path = self.current_dir().to_string_lossy().to_string();
        let _ = crate::config::save(&cfg);
    }

    // ================= signals =================

    fn setup_signals(self: &Rc<Self>) {
        {
            let this = Rc::clone(self);
            self.grid_view.connect_activate(move |_, pos| this.activate_position(pos));
        }
        {
            let this = Rc::clone(self);
            self.list_box
                .connect_row_activated(move |_, row| this.activate_list_row(row));
        }
        {
            let this = Rc::clone(self);
            self.devices_view.connect_row_activated(move |_, row| {
                let name = row.widget_name().to_string();
                if let Some(idx) = name
                    .strip_prefix("devrow:")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    this.activate_device_view_row(idx);
                }
            });
        }
        {
            let this = Rc::clone(self);
            self.selection.connect_selection_changed(move |_, _, _| {
                this.update_selection_status();
            });
        }
        {
            let this = Rc::clone(self);
            self.list_box.connect_selected_rows_changed(move |_| {
                this.update_selection_status();
            });
        }
        {
            let this = Rc::clone(self);
            self.search_entry.connect_changed(move |e| {
                if e.text().is_empty() {
                    this.clear_search();
                }
            });
        }
        {
            let this = Rc::clone(self);
            self.search_entry.connect_activate(move |e| {
                let text = e.text().to_string();
                this.run_search(text);
            });
        }
        {
            let this = Rc::clone(self);
            self.search_close.connect_clicked(move |_| this.clear_search());
        }
        {
            let this = Rc::clone(self);
            self.search_subfolders.connect_toggled(move |_| {
                let text = this.search_entry.text().to_string();
                if !text.is_empty() && this.shared.search_active.get() {
                    this.run_search(text);
                }
            });
        }
    }

    fn setup_context_menus(self: &Rc<Self>) {
        // Icon view: right click selects the item under the pointer.
        {
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(3);
            let this = Rc::downgrade(self);
            gesture.connect_pressed(move |_g, n_press, x, y| {
                if n_press != 1 {
                    return;
                }
                let Some(this) = this.upgrade() else { return };
                let Some(widget) = this.grid_view.pick(x, y, gtk4::PickFlags::DEFAULT) else {
                    return;
                };
                let mut cur = Some(widget);
                let mut index: Option<u32> = None;
                while let Some(w) = cur {
                    if w.widget_name().starts_with("raja-idx-") {
                        index = w
                            .widget_name()
                            .trim_start_matches("raja-idx-")
                            .parse::<u32>()
                            .ok();
                        break;
                    }
                    cur = w.parent();
                }
                if let Some(idx) = index {
                    this.selection.unselect_all();
                    this.selection.select_item(idx, false);
                }
                let menu = this.build_file_menu();
                let popover = gtk4::PopoverMenu::from_model(Some(&menu));
                popover.set_has_arrow(true);
                popover.set_parent(&this.grid_view);
                popover.set_pointing_to(Some(&gdk4::Rectangle::new(x as i32, y as i32, 1, 1)));
                popover.popup();
            });
            self.grid_view.add_controller(gesture);
        }

        // List view.
        {
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(3);
            let this = Rc::downgrade(self);
            gesture.connect_pressed(move |_g, n_press, x, y| {
                if n_press != 1 {
                    return;
                }
                let Some(this) = this.upgrade() else { return };
                let menu = this.build_file_menu();
                let popover = gtk4::PopoverMenu::from_model(Some(&menu));
                popover.set_has_arrow(true);
                popover.set_parent(&this.list_box);
                popover.set_pointing_to(Some(&gdk4::Rectangle::new(x as i32, y as i32, 1, 1)));
                popover.popup();
            });
            self.list_box.add_controller(gesture);
        }

        // Devices view: context menu with Open/Mount/Eject/Safely Remove.
        {
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(3);
            let this = Rc::downgrade(self);
            gesture.connect_pressed(move |_g, n_press, x, y| {
                if n_press != 1 {
                    return;
                }
                let Some(this) = this.upgrade() else { return };
                let Some(widget) = this.devices_view.pick(x, y, gtk4::PickFlags::DEFAULT) else {
                    return;
                };
                let mut cur = Some(widget);
                let mut idx: Option<usize> = None;
                while let Some(w) = cur {
                    if let Some(name) = w.widget_name().strip_prefix("devrow:") {
                        idx = name.parse().ok();
                        break;
                    }
                    cur = w.parent();
                }
                let Some(idx) = idx else { return };
                if let Some(row) = this.devices_view.row_at_index(idx as i32) {
                    this.devices_view.select_row(Some(&row));
                }
                this.show_device_context_menu(idx, x, y);
            });
            self.devices_view.add_controller(gesture);
        }
    }

    fn build_file_menu(&self) -> gio::Menu {
        let menu = gio::Menu::new();
        menu.append(Some(i18n::t("action.open").as_str()), Some("win.open"));
        menu.append(
            Some(i18n::t("action.open_with").as_str()),
            Some("win.open-with"),
        );
        menu.append(
            Some(i18n::t("action.open_new_tab").as_str()),
            Some("win.open-new-tab"),
        );
        menu.append(
            Some(i18n::t("action.open_terminal").as_str()),
            Some("win.open-terminal"),
        );
        if self.selected_ejectable_path().is_some() {
            menu.append(Some(i18n::t("action.eject").as_str()), Some("win.eject-path"));
        }
        menu.append_section(None, &gio::Menu::new());
        menu.append(
            Some(i18n::t("action.new_folder").as_str()),
            Some("win.new-folder"),
        );
        menu.append(
            Some(i18n::t("action.new_file").as_str()),
            Some("win.new-file"),
        );
        menu.append(Some(i18n::t("action.rename").as_str()), Some("win.rename"));
        let (del_label, del_action) = if self.shared.config.borrow().permanent_delete {
            (i18n::t("action.delete_permanent"), "win.delete-permanent")
        } else {
            (i18n::t("action.delete"), "win.trash")
        };
        menu.append(Some(del_label.as_str()), Some(del_action));
        menu.append_section(None, &gio::Menu::new());
        menu.append(Some(i18n::t("action.copy").as_str()), Some("win.copy"));
        menu.append(Some(i18n::t("action.cut").as_str()), Some("win.cut"));
        menu.append(Some(i18n::t("action.paste").as_str()), Some("win.paste"));
        menu.append(
            Some(i18n::t("action.copy_path").as_str()),
            Some("win.copy-path"),
        );
        menu.append(
            Some(i18n::t("action.add_bookmark").as_str()),
            Some("win.bookmark"),
        );
        menu.append_section(None, &gio::Menu::new());
        menu.append(
            Some(i18n::t("action.properties").as_str()),
            Some("win.properties"),
        );
        menu
    }

    fn show_device_context_menu(self: &Rc<Self>, idx: usize, x: f64, y: f64) {
        #[derive(Clone, Copy)]
        enum DeviceAction {
            Open,
            Eject,
            Safe,
        }

        let Some(dev) = self.device_at(idx) else { return };
        let popover = gtk4::Popover::new();
        let box_ = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        box_.set_margin_top(6);
        box_.set_margin_bottom(6);
        box_.set_margin_start(6);
        box_.set_margin_end(6);

        let add = |label: String, action: DeviceAction| {
            let btn = gtk4::Button::with_label(&label);
            btn.add_css_class("flat");
            let weak = Rc::downgrade(&self);
            btn.connect_clicked(move |_| {
                let Some(this) = weak.upgrade() else { return };
                match action {
                    DeviceAction::Open => this.activate_device_view_row(idx),
                    DeviceAction::Eject => this.device_unmount(idx),
                    DeviceAction::Safe => this.device_safe_remove(idx),
                }
            });
            box_.append(&btn);
        };

        match &dev.kind {
            DeviceKind::Mounted { .. } => {
                add(i18n::t("action.open"), DeviceAction::Open);
                add(i18n::t("action.eject"), DeviceAction::Eject);
                add(i18n::t("action.safe_remove"), DeviceAction::Safe);
            }
            DeviceKind::Mountable | DeviceKind::Encrypted => {
                add(i18n::t("action.open"), DeviceAction::Open);
            }
            DeviceKind::Unmounted => {}
        }

        popover.set_child(Some(&box_));
        popover.set_parent(&self.devices_view);
        popover.set_pointing_to(Some(&gdk4::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.popup();
    }
}

/// Adjust the grid icon size by `delta` pixels (clamped 24–96), persist
/// it and resize icons in already-bound items immediately.
fn zoom_icons(
    config: &Rc<RefCell<Config>>,
    items: &Rc<RefCell<std::collections::HashMap<u32, glib::object::WeakRef<gtk4::Widget>>>>,
    delta: i32,
) {
    let base = {
        let cfg = config.borrow();
        if cfg.icon_zoom > 0 {
            cfg.icon_zoom
        } else {
            match cfg.icon_size.as_str() {
                "small" => 32,
                "large" => 64,
                _ => 48,
            }
        }
    };
    let new = (base + delta).clamp(24, 96);
    config.borrow_mut().icon_zoom = new;
    let snap = config.borrow().clone();
    let _ = crate::config::save(&snap);
    for w in items.borrow().values().filter_map(|w| w.upgrade()) {
        let mut c = w.first_child();
        while let Some(ch) = c {
            if let Some(img) = ch.downcast_ref::<gtk4::Image>() {
                img.set_pixel_size(new);
            }
            c = ch.next_sibling();
        }
    }
}

/// Compare two entries for the file views. Pure function so it can be
/// unit-tested without a display.
fn compare_entries(
    a: &FileEntry,
    b: &FileEntry,
    key: SortKey,
    asc: bool,
    folders_first: bool,
) -> std::cmp::Ordering {
    if folders_first && a.is_dir != b.is_dir {
        return if a.is_dir {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        };
    }
    let ord = match key {
        SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        SortKey::Size => a.size.cmp(&b.size),
        SortKey::Date => a.modified.cmp(&b.modified),
        SortKey::Type => {
            let ta = if a.is_dir {
                "0".to_string()
            } else {
                a.file_type.clone()
            };
            let tb = if b.is_dir {
                "0".to_string()
            } else {
                b.file_type.clone()
            };
            ta.cmp(&tb)
        }
    };
    if asc {
        ord
    } else {
        ord.reverse()
    }
}

/// Directories that typically are mount points (removable media or network shares).
fn is_ejectable_mount(p: &Path) -> bool {
    let s = p.to_string_lossy();
    s.starts_with("/media/")
        || s.starts_with("/mnt/")
        || s.starts_with("/run/media/")
        || s.contains("/gvfs/")
}

/// Launch a terminal emulator in `dir`, trying common terminals in order.
fn launch_terminal(dir: &Path) -> Result<(), String> {
    use std::process::Command;
    let dir_s = dir.to_string_lossy().to_string();
    // (command, args builder)
    let tries: Vec<(&str, Vec<String>)> = vec![
        ("kgx", vec!["--working-directory".into(), dir_s.clone()]),
        ("gnome-terminal", vec!["--working-directory".into(), dir_s.clone()]),
        ("konsole", vec!["--workdir".into(), dir_s.clone()]),
        ("xfce4-terminal", vec!["--working-directory".into(), dir_s.clone()]),
        ("mate-terminal", vec!["--working-directory".into(), dir_s.clone()]),
        ("lxterminal", vec!["-e".into(), format!("cd '{}' && exec bash", dir_s)]),
        ("alacritty", vec!["--working-directory".into(), dir_s.clone()]),
        ("kitty", vec!["--directory".into(), dir_s.clone()]),
        ("xterm", vec!["-e".into(), format!("cd '{}' && exec ${{SHELL:-sh}}", dir_s)]),
    ];
    let mut last_err = String::new();
    for (cmd, args) in tries {
        match Command::new(cmd).args(&args).spawn() {
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => last_err = e.to_string(),
        }
    }
    if last_err.is_empty() {
        Err("no terminal emulator found".into())
    } else {
        Err(last_err)
    }
}

// ================= drag & drop helpers =================

/// Content provider offering `text/uri-list` + `text/plain` for a path, so
/// files can be dragged out of the app (browsers, other file managers,
/// terminals, etc.).
/// Parse a STRING drop value into paths, accepting both `file://` uri
/// lists (external apps) and raw paths (our own text/plain provider).
fn parse_drop_paths(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() {
                return None;
            }
            if let Ok((p, _)) = glib::filename_from_uri(l) {
                return Some(p);
            }
            let p = PathBuf::from(l);
            p.exists().then_some(p)
        })
        .collect()
}

/// Show the "copy or move?" chooser used whenever files are dragged
/// between the two panes (or onto the main view from the split pane).
/// `on_move`/`on_copy` run with the dragged paths.
fn drop_choice_dialog(
    paths: Vec<PathBuf>,
    parent: Option<&impl IsA<gtk4::Window>>,
    on_move: Rc<dyn Fn(Vec<PathBuf>)>,
    on_copy: Rc<dyn Fn(Vec<PathBuf>)>,
) {
    let dlg = gtk4::Dialog::builder()
        .title(&i18n::t("dialog.copy_or_move"))
        .modal(true)
        .build();
    dlg.set_transient_for(parent);
    let body = gtk4::Label::new(Some(&i18n::tf(
        "msg.drop_confirm",
        &[&paths.len().to_string()],
    )));
    body.set_wrap(true);
    body.set_margin_start(16);
    body.set_margin_end(16);
    body.set_margin_top(16);
    dlg.content_area().append(&body);
    dlg.add_button(&i18n::t("dialog.cancel"), gtk4::ResponseType::Cancel);
    dlg.add_button(&i18n::t("action.copy"), gtk4::ResponseType::Yes);
    let move_btn = dlg.add_button(&i18n::t("action.move"), gtk4::ResponseType::Ok);
    move_btn.add_css_class("suggested-action");

    dlg.connect_response(move |d, resp| {
        match resp {
            gtk4::ResponseType::Yes => on_copy(paths.clone()),
            gtk4::ResponseType::Ok => on_move(paths.clone()),
            _ => {}
        }
        d.close();
    });
    dlg.present();
}

fn uri_drag_provider(path: &Path) -> Option<gdk4::ContentProvider> {
    let mut uri = glib::filename_to_uri(path, None::<&str>).ok()?.to_string();
    uri.push('\n');
    let uri_p = gdk4::ContentProvider::for_bytes(
        "text/uri-list",
        &glib::Bytes::from(&uri.into_bytes()),
    );
    let txt_p = gdk4::ContentProvider::for_bytes(
        "text/plain",
        &glib::Bytes::from(path.to_string_lossy().as_bytes()),
    );
    Some(gdk4::ContentProvider::new_union(&[uri_p, txt_p]))
}

/// Attach a drag source offering the given path (COPY|MOVE).
fn attach_drag_source(widget: &gtk4::Widget, path: PathBuf, shared: &Rc<Shared>) {
    let ds = gtk4::DragSource::new();
    ds.set_actions(gdk4::DragAction::COPY | gdk4::DragAction::MOVE);
    ds.connect_prepare(move |_, _, _| uri_drag_provider(&path));
    mark_drag_pane(&ds, shared);
    widget.add_controller(ds);
}

/// Record which pane a drag started in so drops on the other pane can
/// ask copy-or-move instead of moving silently.
fn mark_drag_pane(ds: &gtk4::DragSource, shared: &Rc<Shared>) {
    let s1 = Rc::clone(shared);
    ds.connect_drag_begin(move |_, _| {
        if let Some(w) = s1.window.upgrade() {
            w.drag_source_pane.set(Some(s1.pane_index));
        }
    });
    let s2 = Rc::clone(shared);
    ds.connect_drag_end(move |_, _, _| {
        if let Some(w) = s2.window.upgrade() {
            w.drag_source_pane.set(None);
        }
    });
}

/// Recursive copy used when a move crosses filesystems.
fn copy_path_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    let md = std::fs::symlink_metadata(src)?;
    if md.file_type().is_symlink() {
        let target = std::fs::read_link(src)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, dst)?;
        return Ok(());
    }
    if md.is_dir() {
        std::fs::create_dir_all(dst)?;
        for e in std::fs::read_dir(src)? {
            let e = e?;
            copy_path_recursive(&e.path(), &dst.join(e.file_name()))?;
        }
    } else {
        std::fs::copy(src, dst)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};

    fn entry(name: &str, is_dir: bool, size: u64) -> FileEntry {
        FileEntry {
            path: PathBuf::from(format!("/tmp/{name}")),
            name: name.to_string(),
            is_dir,
            is_symlink: false,
            size,
            modified: Some(UNIX_EPOCH + Duration::from_secs(1000)),
            file_type: if is_dir { "inode/directory".into() } else { "text/plain".into() },
            icon: None,
            hidden: false,
        }
    }

    // ---------- compare_entries ----------

    #[test]
    fn sort_name_case_insensitive() {
        let a = entry("Banana", false, 0);
        let b = entry("apple", false, 0);
        assert_eq!(
            compare_entries(&a, &b, SortKey::Name, true, false),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            compare_entries(&a, &b, SortKey::Name, false, false),
            std::cmp::Ordering::Less
        );
    }

    #[test]
    fn sort_folders_first() {
        let dir = entry("zzz", true, 0);
        let file = entry("aaa", false, 0);
        assert_eq!(
            compare_entries(&dir, &file, SortKey::Name, true, true),
            std::cmp::Ordering::Less
        );
        // Disabled: pure name order applies.
        assert_eq!(
            compare_entries(&dir, &file, SortKey::Name, true, false),
            std::cmp::Ordering::Greater
        );
    }

    #[test]
    fn sort_by_size_and_date() {
        let small = entry("s", false, 10);
        let big = entry("b", false, 20);
        assert_eq!(
            compare_entries(&small, &big, SortKey::Size, true, false),
            std::cmp::Ordering::Less
        );
        let mut old = entry("o", false, 0);
        old.modified = Some(UNIX_EPOCH);
        let mut new = entry("n", false, 0);
        new.modified = Some(UNIX_EPOCH + Duration::from_secs(5000));
        assert_eq!(
            compare_entries(&old, &new, SortKey::Date, true, false),
            std::cmp::Ordering::Less
        );
    }

    #[test]
    fn sort_by_type_dirs_first_in_type_order() {
        let dir = entry("d", true, 0);
        let mut txt = entry("t", false, 0);
        txt.file_type = "text/plain".into();
        let mut img = entry("i", false, 0);
        img.file_type = "image/png".into();
        // "0" (dir pseudo-type) sorts before "image/png" and "text/plain".
        assert_eq!(
            compare_entries(&dir, &img, SortKey::Type, true, false),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            compare_entries(&img, &txt, SortKey::Type, true, false),
            std::cmp::Ordering::Less
        );
    }

    // ---------- is_ejectable_mount ----------

    #[test]
    fn ejectable_mount_paths() {
        assert!(is_ejectable_mount(Path::new("/media/user/USB")));
        assert!(is_ejectable_mount(Path::new("/mnt/data")));
        assert!(is_ejectable_mount(Path::new("/run/media/user/X")));
        assert!(is_ejectable_mount(Path::new("/run/user/1000/gvfs/smb-share")));
        assert!(!is_ejectable_mount(Path::new("/home/user")));
        assert!(!is_ejectable_mount(Path::new("/")));
    }

    // ---------- parse_drop_paths ----------

    #[test]
    fn parse_drop_paths_uri_and_raw() {
        let dir = std::env::temp_dir().join(format!("raja-drop-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file one.txt");
        fs::write(&file, b"x").unwrap();
        let uri = glib::filename_to_uri(&file, None::<&str>).unwrap().to_string();

        // uri-list line
        let paths = parse_drop_paths(&format!("{uri}\n"));
        assert_eq!(paths, vec![file.clone()]);

        // raw path (our text/plain provider), spaces included
        let paths = parse_drop_paths(&file.to_string_lossy());
        assert_eq!(paths, vec![file.clone()]);

        // mixed lines, blanks and junk
        let text = format!("\n{uri}\nnot a path at all\n{}\n", file.display());
        let paths = parse_drop_paths(&text);
        assert_eq!(paths.len(), 2);

        // nonexistent raw path is filtered out
        let paths = parse_drop_paths("/definitely/not/here.xyz");
        assert!(paths.is_empty());
        assert!(parse_drop_paths("").is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    // ---------- copy_path_recursive ----------

    #[test]
    fn copy_path_recursive_nested() {
        let base = std::env::temp_dir().join(format!("raja-cpr-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src");
        fs::create_dir_all(src.join("sub/deep")).unwrap();
        fs::write(src.join("a.txt"), b"aaa").unwrap();
        fs::write(src.join("sub/deep/b.txt"), b"bb").unwrap();

        let dst = base.join("dst");
        fs::create_dir_all(&dst).unwrap();
        copy_path_recursive(&src, &dst.join("src")).unwrap();
        assert_eq!(fs::read(dst.join("src/a.txt")).unwrap(), b"aaa");
        assert_eq!(fs::read(dst.join("src/sub/deep/b.txt")).unwrap(), b"bb");
        fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn copy_path_recursive_missing_src_errors() {
        let dst = std::env::temp_dir().join(format!("raja-cpr-miss-{}", std::process::id()));
        assert!(copy_path_recursive(
            Path::new("/definitely/missing-xyz"),
            &dst
        )
        .is_err());
    }
}
