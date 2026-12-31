//! Tile grid and details list: cell factories, thumbnails and drag source.

use super::*;
use gtk::gdk_pixbuf;
use std::path::PathBuf;

const TILE: i32 = 132;

/// The widgets inside one tile.
#[derive(Clone)]
struct TileParts {
    pic: gtk::Picture,
    icon: gtk::Image,
    meta: gtk::Label,
    name: gtk::Label,
}

/// The widgets inside one Name cell of the details list.
#[derive(Clone)]
struct NameParts {
    square: gtk::Box,
    icon: gtk::Image,
    label: gtk::Label,
}

#[derive(Clone)]
enum Parts {
    Tile(TileParts),
    Name(NameParts),
    Text,
}

struct CellInfo {
    list_item: glib::WeakRef<gtk::ListItem>,
    parts: Parts,
    /// URI of the item currently bound (tiles only), so a late thumbnail
    /// isn't shown on a recycled tile.
    bound_uri: String,
}

/// Typed data for every cell widget the factories create, keyed by the cell's
/// root widget. Entries are added in `setup` and removed in `teardown`.
#[derive(Default)]
pub(super) struct Cells(RefCell<HashMap<gtk::Widget, CellInfo>>);

impl Cells {
    fn add(&self, widget: &impl IsA<gtk::Widget>, li: &gtk::ListItem, parts: Parts) {
        let info = CellInfo { list_item: li.downgrade(), parts, bound_uri: String::new() };
        self.0.borrow_mut().insert(widget.clone().upcast(), info);
    }

    fn remove(&self, widget: &gtk::Widget) {
        self.0.borrow_mut().remove(widget);
    }

    fn parts(&self, widget: &gtk::Widget) -> Option<Parts> {
        self.0.borrow().get(widget).map(|c| c.parts.clone())
    }

    fn list_item(&self, widget: &gtk::Widget) -> Option<gtk::ListItem> {
        self.0.borrow().get(widget).and_then(|c| c.list_item.upgrade())
    }

    fn set_bound_uri(&self, widget: &gtk::Widget, uri: &str) {
        if let Some(c) = self.0.borrow_mut().get_mut(widget) {
            c.bound_uri = uri.to_string();
        }
    }

    fn is_bound_to(&self, widget: &gtk::Widget, uri: &str) -> bool {
        self.0.borrow().get(widget).is_some_and(|c| c.bound_uri == uri)
    }

    /// Draw the icon of every tile and row again. Changing only the icons
    /// leaves the list alone, so selection and scroll position stay put.
    pub(super) fn redraw_icons(&self) {
        for c in self.0.borrow().values() {
            let Some(it) = c.list_item.upgrade().and_then(|li| li.item()).as_ref().and_then(item_of) else { continue };
            match &c.parts {
                Parts::Tile(TileParts { icon, .. }) | Parts::Name(NameParts { icon, .. }) => set_icon(icon, &it),
                Parts::Text => {}
            }
        }
    }
}

fn list_item(obj: &glib::Object) -> &gtk::ListItem {
    obj.downcast_ref::<gtk::ListItem>().expect("factories only produce ListItems")
}

fn set_kind_class(w: &impl IsA<gtk::Widget>, kind: fileops::Kind) {
    for c in w.css_classes() {
        if c.starts_with("kind-") {
            w.remove_css_class(&c);
        }
    }
    w.add_css_class(kind.css_class());
}

/// Register setup/teardown on a factory so its cells are tracked in `Win::cells`.
/// `make` builds the cell widget and its parts.
fn track_cells(
    factory: &gtk::SignalListItemFactory,
    weak: &Weak<Win>,
    make: impl Fn(&gtk::ListItem, &Weak<Win>) -> (gtk::Widget, Parts) + 'static,
) {
    let w = weak.clone();
    factory.connect_setup(move |_, obj| {
        let li = list_item(obj);
        let (widget, parts) = make(li, &w);
        if let Some(s) = w.upgrade() {
            s.cells.add(&widget, li, parts);
        }
        li.set_child(Some(&widget));
    });
    let w = weak.clone();
    factory.connect_teardown(move |_, obj| {
        if let (Some(s), Some(child)) = (w.upgrade(), list_item(obj).child()) {
            s.cells.remove(&child);
        }
    });
}

pub(super) fn tile_factory(weak: &Weak<Win>) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    track_cells(&f, weak, tile_widget);
    let w = weak.clone();
    f.connect_bind(move |_, obj| {
        if let Some(s) = w.upgrade() {
            s.tile_bind(list_item(obj));
        }
    });
    let w = weak.clone();
    f.connect_unbind(move |_, obj| {
        if let (Some(s), Some(child)) = (w.upgrade(), list_item(obj).child()) {
            s.cells.set_bound_uri(&child, "");
        }
    });
    f
}

/// Adds the details columns and returns them paired with the sort key their
/// header sorts by.
///
/// The header sorters only make the titles clickable and draw the arrow; the
/// real ordering is done by `sort_items` from the settings. Each one also
/// writes its key into `probe` when called, which is how a header click is
/// told apart on GTK 4.8 (no `primary-sort-column` before 4.10): see
/// `Win::connect_sort_header`.
pub(super) fn add_detail_columns(
    details: &gtk::ColumnView,
    weak: &Weak<Win>,
    probe: &Rc<Cell<Option<SortKey>>>,
) -> Vec<(SortKey, gtk::ColumnViewColumn)> {
    let header_sorter = |key: SortKey| {
        let probe = probe.clone();
        gtk::CustomSorter::new(move |_, _| {
            if probe.get().is_none() {
                probe.set(Some(key));
            }
            gtk::Ordering::Smaller
        })
    };
    let mut cols = Vec::new();
    let nf = gtk::SignalListItemFactory::new();
    track_cells(&nf, weak, name_widget);
    let w = weak.clone();
    nf.connect_bind(move |_, obj| {
        if let Some(s) = w.upgrade() {
            s.name_bind(list_item(obj));
        }
    });
    let name_col = gtk::ColumnViewColumn::builder()
        .title("NAME")
        .factory(&nf)
        .expand(true)
        .resizable(true)
        .sorter(&header_sorter(SortKey::Name))
        .build();
    details.append_column(&name_col);
    cols.push((SortKey::Name, name_col));

    type TextFn = fn(&FileItem) -> String;
    let text_cols: [(SortKey, &str, TextFn, bool, i32); 3] = [
        (SortKey::Modified, "DATE MODIFIED", |i| fileops::human_time(i.mtime), false, 170),
        (SortKey::Type, "TYPE", |i| i.type_desc.clone(), false, 180),
        (SortKey::Size, "SIZE", |i| if i.is_dir { String::new() } else { fileops::human_size(i.size) }, true, 100),
    ];
    for (key, title, text, right_align, width) in text_cols {
        let fac = gtk::SignalListItemFactory::new();
        track_cells(&fac, weak, move |_, _| {
            let l = gtk::Label::builder()
                .xalign(if right_align { 1.0 } else { 0.0 })
                .ellipsize(pango::EllipsizeMode::End)
                .build();
            l.add_css_class("dim");
            (l.upcast(), Parts::Text)
        });
        fac.connect_bind(move |_, obj| {
            let li = list_item(obj);
            if let (Some(l), Some(it)) = (li.child().and_downcast::<gtk::Label>(), li.item().as_ref().and_then(item_of)) {
                l.set_text(&text(&it));
            }
        });
        let col = gtk::ColumnViewColumn::builder()
            .title(title)
            .factory(&fac)
            .resizable(true)
            .fixed_width(width)
            .sorter(&header_sorter(key))
            .build();
        details.append_column(&col);
        cols.push((key, col));
    }
    cols
}

fn tile_widget(li: &gtk::ListItem, weak: &Weak<Win>) -> (gtk::Widget, Parts) {
    let ov = gtk::Overlay::new();
    ov.add_css_class("tile");
    ov.set_overflow(gtk::Overflow::Hidden); // clip thumbnails to rounded tiles (Aero)
    let base = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    base.set_size_request(TILE, TILE);
    ov.set_child(Some(&base));
    let pic = gtk::Picture::builder().can_shrink(true).visible(false).content_fit(gtk::ContentFit::Cover).build();
    ov.add_overlay(&pic);
    // A sheet over the tile's colour or thumbnail and under its icon and
    // labels. Empty unless a mode paints it (Bubble Wrap wraps the selection).
    let wrap = gtk::Box::builder().can_target(false).build();
    wrap.add_css_class("tile-wrap");
    ov.add_overlay(&wrap);
    let icon = gtk::Image::builder()
        .pixel_size(46)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .margin_bottom(18)
        .build();
    icon.add_css_class("tile-icon");
    ov.add_overlay(&icon);
    let meta = gtk::Label::builder().halign(gtk::Align::End).valign(gtk::Align::Start).build();
    meta.add_css_class("tile-meta");
    ov.add_overlay(&meta);
    let name = gtk::Label::builder()
        .xalign(0.0)
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::End)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .lines(2)
        .ellipsize(pango::EllipsizeMode::End)
        .max_width_chars(14)
        .width_chars(14)
        .build();
    name.add_css_class("tile-name");
    ov.add_overlay(&name);
    add_drag_source(&ov, li, weak);
    (ov.upcast(), Parts::Tile(TileParts { pic, icon, meta, name }))
}

fn name_widget(li: &gtk::ListItem, weak: &Weak<Win>) -> (gtk::Widget, Parts) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let square = gtk::Box::builder().valign(gtk::Align::Center).hexpand(false).width_request(28).height_request(28).build();
    square.add_css_class("square-icon");
    let icon = gtk::Image::builder()
        .pixel_size(16)
        .hexpand(true)
        .vexpand(true)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    square.append(&icon);
    row.append(&square);
    let label = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::Middle).build();
    row.append(&label);
    add_drag_source(&row, li, weak);
    (row.upcast(), Parts::Name(NameParts { square, icon, label }))
}

fn set_icon(img: &gtk::Image, it: &FileItem) {
    match it.gicon(shared().settings.borrow().full_colour_icons) {
        Some(i) => img.set_from_gicon(&i),
        None => img.set_icon_name(Some("text-x-generic-symbolic")),
    }
}

fn show_thumb(p: &TileParts, tex: Option<&gdk::Texture>) {
    let has = tex.is_some();
    p.pic.set_paintable(tex);
    p.pic.set_visible(has);
    // Lets a mode dress a thumbnail differently from an icon.
    if let Some(tile) = p.pic.parent() {
        if has { tile.add_css_class("has-thumb") } else { tile.remove_css_class("has-thumb") }
    }
    p.icon.set_visible(!has);
    p.meta.set_visible(!has);
    if has {
        p.name.add_css_class("on-image");
    } else {
        p.name.remove_css_class("on-image");
    }
}

/// Lets tiles and rows be dragged to other folders or apps.
fn add_drag_source(widget: &impl IsA<gtk::Widget>, li: &gtk::ListItem, weak: &Weak<Win>) {
    let src = gtk::DragSource::builder().actions(gdk::DragAction::COPY | gdk::DragAction::MOVE).build();
    let li = li.downgrade();
    let w = weak.clone();
    src.connect_prepare(move |_, _, _| {
        // Not out of a picker: a slip would move the file being chosen.
        let s = w.upgrade().filter(|s| s.pick.is_none())?;
        let pos = li.upgrade()?.position();
        if pos == gtk::INVALID_LIST_POSITION {
            return None;
        }
        if !s.selection.is_selected(pos) {
            s.selection.select_item(pos, true);
        }
        let files: Vec<gio::File> = s.selected_items().iter().map(|i| i.file()).collect();
        if files.is_empty() {
            return None;
        }
        Some(gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()))
    });
    let wd = widget.as_ref().downgrade();
    src.connect_drag_begin(move |s, _| {
        if let Some(wd) = wd.upgrade() {
            s.set_icon(Some(&gtk::WidgetPaintable::new(Some(&wd))), 10, 10);
        }
    });
    widget.add_controller(src);
}

impl Win {
    fn tile_bind(self: &Rc<Self>, li: &gtk::ListItem) {
        let Some(ov) = li.child() else { return };
        let Some(it) = li.item().as_ref().and_then(item_of) else { return };
        let Some(Parts::Tile(p)) = self.cells.parts(&ov) else { return };
        self.cells.set_bound_uri(&ov, &it.uri);
        set_kind_class(&ov, it.kind);
        if it.hidden {
            ov.add_css_class("hidden-file");
        } else {
            ov.remove_css_class("hidden-file");
        }
        p.name.set_text(&it.display);
        let size = if it.is_dir { String::new() } else { fileops::human_size(it.size) };
        let tip = if it.is_dir {
            format!("{}\n{}", it.display, it.type_desc)
        } else {
            format!("{}\n{} · {}", it.display, it.type_desc, size)
        };
        ov.set_tooltip_text(Some(&tip));
        p.meta.set_text(&size);
        set_icon(&p.icon, &it);
        let cached = self.st.borrow().thumbs.get(&it.uri).cloned();
        match cached {
            Some(tex) => show_thumb(&p, tex.as_ref()),
            None => {
                show_thumb(&p, None);
                self.request_thumb(&ov, &it);
            }
        }
    }

    fn name_bind(&self, li: &gtk::ListItem) {
        let Some(row) = li.child() else { return };
        let Some(it) = li.item().as_ref().and_then(item_of) else { return };
        let Some(Parts::Name(p)) = self.cells.parts(&row) else { return };
        set_kind_class(&p.square, it.kind);
        set_icon(&p.icon, &it);
        p.label.set_text(&it.display);
        row.set_opacity(if it.hidden { 0.6 } else { 1.0 });
    }

    /// Load a thumbnail (XFCE's tumbler cache, or the image itself) off-thread.
    fn request_thumb(self: &Rc<Self>, tile: &gtk::Widget, it: &FileItem) {
        let small_image = it.kind == fileops::Kind::Image && it.size < 30_000_000;
        let path: Option<PathBuf> = it.thumb_path.clone().or_else(|| it.local_path.clone().filter(|_| small_image));
        let Some(path) = path else { return };
        let uri = it.uri.clone();
        self.st.borrow_mut().thumbs.insert(uri.clone(), None); // in flight
        let w = self.weak();
        let tile = tile.downgrade();
        glib::spawn_future_local(async move {
            // Pixbufs aren't Send, so hand raw pixels back to the main thread.
            let raw = gio::spawn_blocking(move || {
                let p = gdk_pixbuf::Pixbuf::from_file_at_scale(&path, TILE * 2, TILE * 2, true).ok()?;
                let p = p.apply_embedded_orientation().unwrap_or(p);
                Some((p.width(), p.height(), p.rowstride() as usize, p.has_alpha(), p.read_pixel_bytes()))
            })
            .await
            .ok()
            .flatten();
            let Some(s) = w.upgrade() else { return };
            // Moving to another folder clears the cache; drop results for the old one.
            if !matches!(s.st.borrow().thumbs.get(&uri), Some(None)) {
                return;
            }
            let tex = raw.map(|(w, h, stride, alpha, bytes)| {
                let fmt = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                gdk::MemoryTexture::new(w, h, fmt, &bytes, stride).upcast::<gdk::Texture>()
            });
            {
                let mut st = s.st.borrow_mut();
                if st.thumbs.len() > 800 {
                    st.thumbs.clear();
                }
                st.thumbs.insert(uri.clone(), tex.clone());
            }
            let Some(tile) = tile.upgrade() else { return };
            if s.cells.is_bound_to(&tile, &uri) {
                if let Some(Parts::Tile(p)) = s.cells.parts(&tile) {
                    show_thumb(&p, tex.as_ref());
                }
            }
        });
    }

    /// The list item under a point of the view stack, if any.
    pub(super) fn list_item_at(&self, x: f64, y: f64) -> Option<gtk::ListItem> {
        let stop = self.view_stack.upcast_ref::<gtk::Widget>();
        let mut w = self.view_stack.pick(x, y, gtk::PickFlags::DEFAULT);
        while let Some(cur) = w.filter(|c| c != stop) {
            if let Some(li) = self.cells.list_item(&cur) {
                return Some(li);
            }
            w = cur.parent();
        }
        None
    }
}
