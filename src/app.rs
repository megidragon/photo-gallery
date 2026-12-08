use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Key, Layout, Rect, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::loader::{FullLoader, ThumbJob, ThumbLoader};
use crate::store::{thumb_cache_dir, SortKey, Store};
use crate::transition::{self, Frame, Transition, TransitionKind};
use crate::util::{format_date, format_size, natural_cmp, splitmix, time_seed};

const IMAGE_EXTS: [&str; 10] = [
    "jpg", "jpeg", "jfif", "png", "gif", "bmp", "webp", "tif", "tiff", "ico",
];
const MAX_THUMB_TEXTURES: usize = 2500;
const SPEEDS: [f32; 12] = [0.5, 1.0, 2.0, 3.0, 4.0, 5.0, 7.0, 10.0, 15.0, 20.0, 30.0, 60.0];
const GOLD: Color32 = Color32::from_rgb(255, 200, 60);
const HEART: Color32 = Color32::from_rgb(240, 70, 95);
const UI_HIDE_SECS: f32 = 2.5;

#[derive(Clone)]
struct Entry {
    id: u64,
    path: PathBuf,
    /// Ruta absoluta como texto: clave en favoritos / colecciones / valoraciones.
    key: String,
    name: String,
    name_lower: String,
    rel_lower: String,
    ext: String,
    modified: i64,
    size: u64,
}

#[derive(Clone, PartialEq)]
enum Source {
    All,
    Favorites,
    Collection(String),
    Folder(PathBuf),
}

enum Thumb {
    Ready(TextureHandle, u64),
    Failed,
}

enum FullState {
    Ready(TextureHandle, [u32; 2]),
    Failed(String),
}

struct FolderRow {
    path: PathBuf,
    name: String,
    depth: usize,
    count: usize,
}

type RawEntry = (PathBuf, i64, u64);

struct ScanJob {
    root: PathBuf,
    rx: Receiver<Vec<RawEntry>>,
    count: Arc<AtomicUsize>,
}

struct Viewer {
    pos: usize,
    /// 1.0 = ajustada a la ventana.
    zoom: f32,
    offset: Vec2,
    playing: bool,
    last_advance: Instant,
    last_mouse: Instant,
    /// Lo último que se pintó: punto de partida de la siguiente transición.
    last_frame: Option<Frame>,
    transition: Option<Transition>,
}

enum Nav {
    Next,
    Prev,
    First,
    Last,
    Auto,
}

enum Dialog {
    None,
    ConfirmDelete(Vec<u64>),
    NewCollection { name: String, ids: Vec<u64> },
    RenameCollection { old: String, name: String },
    DeleteCollection(String),
    Help,
}

enum Action {
    PickFolder,
    Rescan,
    SetSource(Source),
    OpenViewer { pos: usize, play: bool },
    ToggleFav(Vec<u64>),
    SetRating(Vec<u64>, u8),
    AddToCollection(String, Vec<u64>),
    RemoveFromCollection(String, Vec<u64>),
    CreateCollection(String, Vec<u64>),
    RenameCollection(String, String),
    DeleteCollection(String),
    Delete(Vec<u64>),
    Reveal(u64),
    OpenExternal(u64),
    CopyPath(u64),
    ShowDialog(Dialog),
    ToggleTheme,
}

pub struct GalleryApp {
    ctx: egui::Context,
    store: Store,
    store_dirty: bool,
    last_save: Instant,

    root: Option<PathBuf>,
    entries: Vec<Entry>,
    id_index: HashMap<u64, usize>,
    next_id: u64,
    folders: Vec<FolderRow>,
    scan: Option<ScanJob>,
    generation: u64,

    source: Source,
    search: String,
    min_rating: u8,
    view: Vec<usize>,
    view_dirty: bool,
    shuffle_seed: u64,
    rng: u64,

    fav_count: usize,
    coll_counts: HashMap<String, usize>,
    counts_dirty: bool,

    selection: HashSet<u64>,
    anchor: Option<usize>,
    scroll_to: Option<u64>,

    frame: u64,
    thumbs: HashMap<u64, Thumb>,
    thumb_loader: ThumbLoader,
    full: HashMap<u64, FullState>,
    full_pending: HashSet<u64>,
    full_loader: FullLoader,
    rotations: HashMap<u64, u8>,

    viewer: Option<Viewer>,
    fullscreen: bool,
    dialog: Dialog,
    toast: Option<(String, Instant)>,
}

impl GalleryApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        let ctx = cc.egui_ctx.clone();
        let store = Store::load();
        apply_theme(&ctx, store.settings.dark);
        let seed = time_seed();
        let mut app = Self {
            thumb_loader: ThumbLoader::new(ctx.clone(), thumb_cache_dir()),
            full_loader: FullLoader::new(ctx.clone()),
            ctx,
            store,
            store_dirty: false,
            last_save: Instant::now(),
            root: None,
            entries: Vec::new(),
            id_index: HashMap::new(),
            next_id: 0,
            folders: Vec::new(),
            scan: None,
            generation: 0,
            source: Source::All,
            search: String::new(),
            min_rating: 0,
            view: Vec::new(),
            view_dirty: false,
            shuffle_seed: seed,
            rng: splitmix(seed),
            fav_count: 0,
            coll_counts: HashMap::new(),
            counts_dirty: true,
            selection: HashSet::new(),
            anchor: None,
            scroll_to: None,
            frame: 0,
            thumbs: HashMap::new(),
            full: HashMap::new(),
            full_pending: HashSet::new(),
            rotations: HashMap::new(),
            viewer: None,
            fullscreen: false,
            dialog: Dialog::None,
            toast: None,
        };
        let start = initial.or_else(|| app.store.last_root.clone().filter(|p| p.is_dir()));
        if let Some(root) = start {
            app.start_scan(root);
        }
        app
    }

    // ------------------------------------------------------------ biblioteca

    fn start_scan(&mut self, root: PathBuf) {
        let count = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();
        let (thread_root, thread_count, ctx) = (root.clone(), count.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let mut out: Vec<RawEntry> = Vec::new();
            for entry in walkdir::WalkDir::new(&thread_root)
                .into_iter()
                .filter_map(Result::ok)
            {
                if !entry.file_type().is_file() {
                    continue;
                }
                let is_image = entry
                    .path()
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| IMAGE_EXTS.contains(&e.to_ascii_lowercase().as_str()));
                if !is_image {
                    continue;
                }
                let (modified, size) = entry
                    .metadata()
                    .map(|m| {
                        let secs = m
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map_or(0, |d| d.as_secs() as i64);
                        (secs, m.len())
                    })
                    .unwrap_or((0, 0));
                out.push((entry.into_path(), modified, size));
                thread_count.fetch_add(1, Ordering::Relaxed);
            }
            let _ = tx.send(out);
            ctx.request_repaint();
        });
        self.scan = Some(ScanJob { root, rx, count });
    }

    fn poll_scan(&mut self) {
        let Some(job) = &self.scan else { return };
        match job.rx.try_recv() {
            Ok(raw) => {
                let job = self.scan.take().unwrap();
                self.load_library(job.root, raw);
            }
            Err(TryRecvError::Empty) => self.ctx.request_repaint_after(Duration::from_millis(120)),
            Err(TryRecvError::Disconnected) => self.scan = None,
        }
    }

    fn load_library(&mut self, root: PathBuf, raw: Vec<RawEntry>) {
        self.generation += 1;
        self.thumbs.clear();
        self.full.clear();
        self.full_pending.clear();
        self.rotations.clear();
        self.selection.clear();
        self.anchor = None;
        if self.root.as_ref() != Some(&root) || matches!(self.source, Source::Folder(_)) {
            self.source = Source::All;
        }

        let mut next_id = self.next_id;
        self.entries = raw
            .into_iter()
            .map(|(path, modified, size)| {
                next_id += 1;
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let rel = path.strip_prefix(&root).unwrap_or(&path);
                Entry {
                    id: next_id,
                    key: path.to_string_lossy().into_owned(),
                    name_lower: name.to_lowercase(),
                    rel_lower: rel.to_string_lossy().to_lowercase(),
                    ext: path
                        .extension()
                        .map(|e| e.to_string_lossy().to_lowercase())
                        .unwrap_or_default(),
                    name,
                    path,
                    modified,
                    size,
                }
            })
            .collect();
        self.next_id = next_id;

        let jobs = self.entries.iter().map(thumb_job).collect();
        self.thumb_loader.reset(self.generation, jobs);

        self.toast(format!("{} imágenes encontradas", self.entries.len()));
        self.store.last_root = Some(root.clone());
        self.root = Some(root);
        self.store_dirty = true;
        self.rebuild_index();
        self.rebuild_folders();
        self.counts_dirty = true;
        self.view_dirty = true;
    }

    fn rebuild_index(&mut self) {
        self.id_index = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id, i))
            .collect();
    }

    fn rebuild_folders(&mut self) {
        self.folders.clear();
        let Some(root) = &self.root else { return };
        let mut map: BTreeMap<PathBuf, usize> = BTreeMap::new();
        for e in &self.entries {
            let mut dir = e.path.parent();
            while let Some(d) = dir {
                if d == root || !d.starts_with(root) {
                    break;
                }
                match map.get_mut(d) {
                    Some(c) => *c += 1,
                    None => {
                        map.insert(d.to_path_buf(), 1);
                    }
                }
                dir = d.parent();
            }
        }
        self.folders = map
            .into_iter()
            .map(|(path, count)| FolderRow {
                depth: path
                    .strip_prefix(root)
                    .map_or(0, |r| r.components().count().saturating_sub(1)),
                name: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path,
                count,
            })
            .collect();
    }

    fn recount(&mut self) {
        self.counts_dirty = false;
        let favs = &self.store.favorites;
        self.fav_count = self.entries.iter().filter(|e| favs.contains(&e.key)).count();
        self.coll_counts = self
            .store
            .collections
            .iter()
            .map(|(name, set)| {
                let n = self.entries.iter().filter(|e| set.contains(&e.key)).count();
                (name.clone(), n)
            })
            .collect();
    }

    fn rebuild_view(&mut self) {
        self.view_dirty = false;
        let needle = self.search.trim().to_lowercase();
        let store = &self.store;
        let coll = match &self.source {
            Source::Collection(name) => store.collections.get(name),
            _ => None,
        };
        let source = &self.source;
        let min_rating = self.min_rating;
        let entries = &self.entries;
        let mut view: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                let in_source = match source {
                    Source::All => true,
                    Source::Favorites => store.favorites.contains(&e.key),
                    Source::Collection(_) => coll.is_some_and(|c| c.contains(&e.key)),
                    Source::Folder(p) => e.path.starts_with(p),
                };
                in_source
                    && (needle.is_empty() || e.rel_lower.contains(&needle))
                    && (min_rating == 0
                        || store.ratings.get(&e.key).copied().unwrap_or(0) >= min_rating)
            })
            .map(|(i, _)| i)
            .collect();

        let by_name = |a: &usize, b: &usize| {
            natural_cmp(&entries[*a].name_lower, &entries[*b].name_lower)
                .then_with(|| entries[*a].path.cmp(&entries[*b].path))
        };
        let seed = self.shuffle_seed;
        match store.settings.sort {
            SortKey::Name => view.sort_by(by_name),
            SortKey::Date => view.sort_by(|a, b| {
                entries[*a]
                    .modified
                    .cmp(&entries[*b].modified)
                    .then_with(|| by_name(a, b))
            }),
            SortKey::Size => view.sort_by(|a, b| {
                entries[*a]
                    .size
                    .cmp(&entries[*b].size)
                    .then_with(|| by_name(a, b))
            }),
            SortKey::Type => view.sort_by(|a, b| {
                entries[*a]
                    .ext
                    .cmp(&entries[*b].ext)
                    .then_with(|| by_name(a, b))
            }),
            SortKey::Folder => {
                view.sort_by(|a, b| natural_cmp(&entries[*a].rel_lower, &entries[*b].rel_lower))
            }
            SortKey::Random => view.sort_by_key(|&i| splitmix(entries[i].id ^ seed)),
        }
        if store.settings.descending && store.settings.sort != SortKey::Random {
            view.reverse();
        }
        self.view = view;
        self.anchor = None;
    }

    // -------------------------------------------------------------- helpers

    fn entry(&self, id: u64) -> Option<&Entry> {
        self.id_index.get(&id).map(|&i| &self.entries[i])
    }

    fn keys_of(&self, ids: &[u64]) -> Vec<String> {
        ids.iter()
            .filter_map(|id| self.entry(*id).map(|e| e.key.clone()))
            .collect()
    }

    fn is_fav(&self, id: u64) -> bool {
        self.entry(id)
            .is_some_and(|e| self.store.favorites.contains(&e.key))
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
        self.ctx.request_repaint_after(Duration::from_secs(4));
    }

    fn dialog_open(&self) -> bool {
        !matches!(self.dialog, Dialog::None)
    }

    fn next_rand(&mut self) -> u64 {
        self.rng = splitmix(self.rng);
        self.rng
    }

    fn set_fullscreen(&mut self, on: bool) {
        if self.fullscreen != on {
            self.fullscreen = on;
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        }
    }

    /// La selección actual en el orden en que se ve.
    fn selected_ids(&self) -> Vec<u64> {
        self.view
            .iter()
            .map(|&i| self.entries[i].id)
            .filter(|id| self.selection.contains(id))
            .collect()
    }

    // ---------------------------------------------------------------- carga

    fn poll_thumbs(&mut self) {
        let mut inserted = false;
        while let Ok(msg) = self.thumb_loader.rx.try_recv() {
            if msg.generation != self.generation {
                continue;
            }
            let thumb = match msg.image {
                Some(img) => Thumb::Ready(
                    self.ctx
                        .load_texture(format!("t{}", msg.id), img, TextureOptions::LINEAR),
                    self.frame,
                ),
                None => Thumb::Failed,
            };
            self.thumbs.insert(msg.id, thumb);
            inserted = true;
        }
        if inserted && self.thumbs.len() > MAX_THUMB_TEXTURES {
            // Libera las texturas que llevan más tiempo sin mostrarse.
            let mut used: Vec<(u64, u64)> = self
                .thumbs
                .iter()
                .filter_map(|(id, t)| match t {
                    Thumb::Ready(_, frame) => Some((*frame, *id)),
                    Thumb::Failed => None,
                })
                .collect();
            used.sort_unstable();
            let excess = self.thumbs.len() - MAX_THUMB_TEXTURES * 4 / 5;
            for (_, id) in used.into_iter().take(excess) {
                self.thumbs.remove(&id);
            }
        }
    }

    fn poll_full(&mut self) {
        while let Ok(msg) = self.full_loader.rx.try_recv() {
            if !self.full_pending.remove(&msg.id) {
                continue;
            }
            let state = match msg.result {
                Ok((img, orig)) => {
                    let options = TextureOptions {
                        mipmap_mode: Some(egui::TextureFilter::Linear),
                        ..TextureOptions::LINEAR
                    };
                    FullState::Ready(
                        self.ctx.load_texture(format!("f{}", msg.id), img, options),
                        orig,
                    )
                }
                Err(e) => FullState::Failed(e),
            };
            self.full.insert(msg.id, state);
        }
    }

    /// Mantiene cargada la imagen actual y sus vecinas; libera el resto.
    fn ensure_full(&mut self, pos: usize) {
        let n = self.view.len();
        if n == 0 {
            return;
        }
        let mut positions = vec![pos];
        if n > 1 {
            positions.push((pos + 1) % n);
            positions.push((pos + n - 1) % n);
        }
        let wanted: HashSet<u64> = positions
            .iter()
            .map(|&p| self.entries[self.view[p]].id)
            .collect();
        self.full.retain(|id, _| wanted.contains(id));
        self.full_pending.retain(|id| wanted.contains(id));
        *self.full_loader.wanted.lock().unwrap() = wanted;
        for p in positions {
            let e = &self.entries[self.view[p]];
            if !self.full.contains_key(&e.id) && self.full_pending.insert(e.id) {
                self.full_loader.request(e.id, e.path.clone());
            }
        }
    }

    // -------------------------------------------------------------- acciones

    fn apply(&mut self, action: Action) {
        match action {
            Action::PickFolder => {
                let mut dialog = rfd::FileDialog::new().set_title("Elige la carpeta de fotos");
                if let Some(root) = &self.root {
                    dialog = dialog.set_directory(root);
                }
                if let Some(dir) = dialog.pick_folder() {
                    self.start_scan(dir);
                }
            }
            Action::Rescan => {
                if let (Some(root), None) = (self.root.clone(), &self.scan) {
                    self.start_scan(root);
                }
            }
            Action::SetSource(source) => {
                self.source = source;
                self.selection.clear();
                self.view_dirty = true;
            }
            Action::OpenViewer { pos, play } => {
                if pos < self.view.len() {
                    let now = Instant::now();
                    self.viewer = Some(Viewer {
                        pos,
                        zoom: 1.0,
                        offset: Vec2::ZERO,
                        playing: play,
                        last_advance: now,
                        last_mouse: now,
                        last_frame: None,
                        transition: None,
                    });
                    apply_theme(&self.ctx, true);
                    if play {
                        self.set_fullscreen(true);
                    }
                }
            }
            Action::ToggleFav(ids) => {
                let keys = self.keys_of(&ids);
                let all = keys.iter().all(|k| self.store.favorites.contains(k));
                for k in keys {
                    if all {
                        self.store.favorites.remove(&k);
                    } else {
                        self.store.favorites.insert(k);
                    }
                }
                self.store_changed(self.source == Source::Favorites);
            }
            Action::SetRating(ids, rating) => {
                for k in self.keys_of(&ids) {
                    if rating == 0 {
                        self.store.ratings.remove(&k);
                    } else {
                        self.store.ratings.insert(k, rating);
                    }
                }
                self.store_changed(self.min_rating > 0);
            }
            Action::AddToCollection(name, ids) => {
                let keys = self.keys_of(&ids);
                let n = keys.len();
                self.store
                    .collections
                    .entry(name.clone())
                    .or_default()
                    .extend(keys);
                self.toast(format!("{n} añadida(s) a «{name}»"));
                self.store_changed(false);
            }
            Action::RemoveFromCollection(name, ids) => {
                let keys = self.keys_of(&ids);
                if let Some(set) = self.store.collections.get_mut(&name) {
                    for k in &keys {
                        set.remove(k);
                    }
                }
                self.store_changed(self.source == Source::Collection(name));
            }
            Action::CreateCollection(name, ids) => {
                let name = name.trim().to_string();
                if !name.is_empty() {
                    let keys = self.keys_of(&ids);
                    self.store
                        .collections
                        .entry(name.clone())
                        .or_default()
                        .extend(keys);
                    self.toast(format!("Colección «{name}» creada"));
                    self.store_changed(false);
                }
            }
            Action::RenameCollection(old, new) => {
                let new = new.trim().to_string();
                if !new.is_empty() && new != old && !self.store.collections.contains_key(&new) {
                    if let Some(set) = self.store.collections.remove(&old) {
                        self.store.collections.insert(new.clone(), set);
                        if self.source == Source::Collection(old) {
                            self.source = Source::Collection(new);
                        }
                        self.store_changed(false);
                    }
                }
            }
            Action::DeleteCollection(name) => {
                self.store.collections.remove(&name);
                if self.source == Source::Collection(name) {
                    self.source = Source::All;
                    self.view_dirty = true;
                }
                self.store_changed(false);
            }
            Action::Delete(ids) => self.delete(ids),
            Action::Reveal(id) => {
                if let Some(e) = self.entry(id) {
                    reveal_in_explorer(&e.path);
                }
            }
            Action::OpenExternal(id) => {
                if let Some(e) = self.entry(id) {
                    let _ = open::that_detached(&e.path);
                }
            }
            Action::CopyPath(id) => {
                if let Some(key) = self.entry(id).map(|e| e.key.clone()) {
                    self.ctx.copy_text(key);
                    self.toast("Ruta copiada");
                }
            }
            Action::ShowDialog(dialog) => self.dialog = dialog,
            Action::ToggleTheme => {
                self.store.settings.dark = !self.store.settings.dark;
                self.store_dirty = true;
                if self.viewer.is_none() {
                    apply_theme(&self.ctx, self.store.settings.dark);
                }
            }
        }
    }

    fn store_changed(&mut self, affects_view: bool) {
        self.store_dirty = true;
        self.counts_dirty = true;
        if affects_view {
            self.view_dirty = true;
        }
    }

    fn delete(&mut self, ids: Vec<u64>) {
        let wanted: HashSet<u64> = ids.into_iter().collect();
        let viewer_id = self
            .viewer
            .as_ref()
            .and_then(|v| self.view.get(v.pos))
            .map(|&i| self.entries[i].id);

        let mut deleted = HashSet::new();
        let mut errors = 0;
        for e in self.entries.iter().filter(|e| wanted.contains(&e.id)) {
            match trash::delete(&e.path) {
                Ok(()) => {
                    deleted.insert(e.id);
                    self.store.favorites.remove(&e.key);
                    self.store.ratings.remove(&e.key);
                    for set in self.store.collections.values_mut() {
                        set.remove(&e.key);
                    }
                }
                Err(_) => errors += 1,
            }
        }
        self.entries.retain(|e| !deleted.contains(&e.id));
        for id in &deleted {
            self.thumbs.remove(id);
            self.full.remove(id);
            self.selection.remove(id);
        }
        self.rebuild_index();
        self.rebuild_folders();
        self.store_changed(false);
        self.rebuild_view();

        if let Some(v) = &mut self.viewer {
            if self.view.is_empty() {
                self.close_viewer();
            } else {
                let kept = viewer_id
                    .filter(|id| !deleted.contains(id))
                    .and_then(|id| self.view.iter().position(|&i| self.entries[i].id == id));
                v.pos = kept.unwrap_or(v.pos).min(self.view.len() - 1);
                v.zoom = 1.0;
                v.offset = Vec2::ZERO;
            }
        }
        if errors > 0 {
            self.toast(format!(
                "{} movida(s) a la papelera, {errors} con error",
                deleted.len()
            ));
        } else {
            self.toast(format!("{} movida(s) a la papelera", deleted.len()));
        }
    }

    fn close_viewer(&mut self) {
        if let Some(v) = self.viewer.take() {
            if let Some(&i) = self.view.get(v.pos) {
                let id = self.entries[i].id;
                self.scroll_to = Some(id);
                self.selection = HashSet::from([id]);
            }
        }
        self.full.clear();
        self.full_pending.clear();
        self.full_loader.wanted.lock().unwrap().clear();
        self.set_fullscreen(false);
        apply_theme(&self.ctx, self.store.settings.dark);
        // Favoritos o valoraciones pueden haber cambiado mientras se veía la foto.
        self.view_dirty = true;
    }

    // ---------------------------------------------------------- barra superior

    fn ui_top(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .button("📂 Abrir carpeta")
                    .on_hover_text("Elige una carpeta; se cargan también sus subcarpetas")
                    .clicked()
                {
                    actions.push(Action::PickFolder);
                }
                if ui
                    .add_enabled(
                        self.root.is_some() && self.scan.is_none(),
                        egui::Button::new("🔄"),
                    )
                    .on_hover_text("Volver a escanear la carpeta (F5)")
                    .clicked()
                {
                    actions.push(Action::Rescan);
                }
                ui.separator();

                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("🔍 Buscar por nombre o carpeta")
                        .desired_width(210.0),
                );
                if search.changed() {
                    self.view_dirty = true;
                }
                if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
                    search.request_focus();
                }
                if !self.search.is_empty() && ui.small_button("✖").clicked() {
                    self.search.clear();
                    self.view_dirty = true;
                }
                ui.separator();

                let s = &mut self.store.settings;
                let before = (s.sort, s.descending, s.thumb_size, s.show_names);
                ui.label("Orden:");
                egui::ComboBox::from_id_salt("sort")
                    .selected_text(s.sort.label())
                    .width(92.0)
                    .show_ui(ui, |ui| {
                        for key in SortKey::ALL {
                            ui.selectable_value(&mut s.sort, key, key.label());
                        }
                    });
                if s.sort == SortKey::Random {
                    if ui
                        .button("🔀 Mezclar")
                        .on_hover_text("Genera otro orden aleatorio")
                        .clicked()
                    {
                        self.shuffle_seed = time_seed();
                        self.view_dirty = true;
                    }
                } else if ui
                    .button(if s.descending { "⬇" } else { "⬆" })
                    .on_hover_text(if s.descending {
                        "Descendente"
                    } else {
                        "Ascendente"
                    })
                    .clicked()
                {
                    s.descending = !s.descending;
                }

                let rating_before = self.min_rating;
                egui::ComboBox::from_id_salt("rating")
                    .selected_text(match self.min_rating {
                        0 => "★ Todas".to_string(),
                        r => format!("★ ≥ {r}"),
                    })
                    .width(70.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.min_rating, 0, "Todas");
                        for r in 1..=5u8 {
                            ui.selectable_value(&mut self.min_rating, r, "★".repeat(r as usize));
                        }
                    });
                ui.separator();

                ui.add(
                    egui::Slider::new(&mut s.thumb_size, 90.0..=380.0)
                        .show_value(false)
                        .step_by(10.0),
                )
                .on_hover_text("Tamaño de las miniaturas");
                ui.checkbox(&mut s.show_names, "Nombres");

                let after = (s.sort, s.descending, s.thumb_size, s.show_names);
                if before != after {
                    self.store_dirty = true;
                    if (before.0, before.1) != (after.0, after.1) {
                        self.view_dirty = true;
                    }
                }
                if rating_before != self.min_rating {
                    self.view_dirty = true;
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("?").on_hover_text("Atajos de teclado (F1)").clicked() {
                        actions.push(Action::ShowDialog(Dialog::Help));
                    }
                    let dark = self.store.settings.dark;
                    if ui
                        .button(if dark { "☀" } else { "🌙" })
                        .on_hover_text("Cambiar tema claro / oscuro")
                        .clicked()
                    {
                        actions.push(Action::ToggleTheme);
                    }
                    if ui
                        .add_enabled(
                            !self.view.is_empty(),
                            egui::Button::new("▶ Presentación"),
                        )
                        .on_hover_text("Reproducción automática a pantalla completa")
                        .clicked()
                    {
                        actions.push(Action::OpenViewer {
                            pos: self.first_selected_pos().unwrap_or(0),
                            play: true,
                        });
                    }
                });
            });
            ui.add_space(4.0);
        });
    }

    fn first_selected_pos(&self) -> Option<usize> {
        if self.selection.is_empty() {
            return None;
        }
        self.view
            .iter()
            .position(|&i| self.selection.contains(&self.entries[i].id))
    }

    // ------------------------------------------------------------ panel lateral

    fn ui_side(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        egui::SidePanel::left("side")
            .resizable(true)
            .default_width(220.0)
            .width_range(150.0..=420.0)
            .show(ctx, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new("BIBLIOTECA").small().weak());
                        self.source_row(
                            ui,
                            Source::All,
                            format!("🖼 Todas las fotos  ({})", self.entries.len()),
                            actions,
                        );
                        self.source_row(
                            ui,
                            Source::Favorites,
                            format!("♥ Favoritas  ({})", self.fav_count),
                            actions,
                        );

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("COLECCIONES").small().weak());
                            if ui
                                .small_button("➕")
                                .on_hover_text("Nueva colección")
                                .clicked()
                            {
                                actions.push(Action::ShowDialog(Dialog::NewCollection {
                                    name: String::new(),
                                    ids: Vec::new(),
                                }));
                            }
                        });
                        if self.store.collections.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Aún no hay colecciones. Clic derecho en una foto para crear una.")
                                        .weak()
                                        .small(),
                                )
                                .wrap(),
                            );
                        }
                        for name in self.store.collections.keys() {
                            let count = self.coll_counts.get(name).copied().unwrap_or(0);
                            let source = Source::Collection(name.clone());
                            let resp = ui.selectable_label(
                                self.source == source,
                                format!("📁 {name}  ({count})"),
                            );
                            if resp.clicked() {
                                actions.push(Action::SetSource(source));
                            }
                            resp.context_menu(|ui| {
                                if ui.button("✏ Renombrar…").clicked() {
                                    actions.push(Action::ShowDialog(Dialog::RenameCollection {
                                        old: name.clone(),
                                        name: name.clone(),
                                    }));
                                    ui.close_menu();
                                }
                                if ui.button("🗑 Eliminar colección…").clicked() {
                                    actions.push(Action::ShowDialog(Dialog::DeleteCollection(
                                        name.clone(),
                                    )));
                                    ui.close_menu();
                                }
                            });
                        }

                        if !self.folders.is_empty() {
                            ui.add_space(10.0);
                            ui.label(RichText::new("CARPETAS").small().weak());
                            for f in &self.folders {
                                ui.horizontal(|ui| {
                                    ui.add_space(f.depth as f32 * 12.0);
                                    let source = Source::Folder(f.path.clone());
                                    if ui
                                        .selectable_label(
                                            self.source == source,
                                            format!("{}  ({})", f.name, f.count),
                                        )
                                        .clicked()
                                    {
                                        actions.push(Action::SetSource(source));
                                    }
                                });
                            }
                        }
                        ui.add_space(8.0);
                    });
            });
    }

    fn source_row(
        &self,
        ui: &mut egui::Ui,
        source: Source,
        label: String,
        actions: &mut Vec<Action>,
    ) {
        if ui.selectable_label(self.source == source, label).clicked() {
            actions.push(Action::SetSource(source));
        }
    }

    // ---------------------------------------------------------- barra de estado

    fn ui_status(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("{} imágenes", self.view.len()));
                if !self.selection.is_empty() {
                    ui.separator();
                    ui.label(format!("{} seleccionadas", self.selection.len()));
                    let ids = self.selected_ids();
                    if ui.small_button("♥").on_hover_text("Favorito (F)").clicked() {
                        actions.push(Action::ToggleFav(ids.clone()));
                    }
                    ui.menu_button("➕ Colección", |ui| {
                        self.collection_menu(ui, &ids, actions);
                    });
                    if ui.small_button("Quitar selección").clicked() {
                        self.selection.clear();
                    }
                }
                if let Some(scan) = &self.scan {
                    ui.separator();
                    ui.spinner();
                    ui.label(format!(
                        "Escaneando… {} imágenes",
                        scan.count.load(Ordering::Relaxed)
                    ));
                }
                let (done, total) = self.thumb_loader.progress();
                if done < total {
                    ui.separator();
                    ui.spinner();
                    ui.label(format!("Precargando miniaturas {done} / {total}"));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some((text, at)) = &self.toast {
                        if at.elapsed().as_secs_f32() < 4.0 {
                            ui.label(RichText::new(text).strong());
                        }
                    } else if let Some(root) = &self.root {
                        ui.label(RichText::new(root.to_string_lossy()).weak());
                    }
                });
            });
        });
    }

    // -------------------------------------------------------------- cuadrícula

    fn grid_shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if ctx.input(|i| i.key_pressed(Key::F1)) && !self.dialog_open() {
            actions.push(Action::ShowDialog(Dialog::Help));
        }
        if self.dialog_open() || ctx.wants_keyboard_input() {
            return;
        }
        let (all, esc, enter, del, fav, rescan, rating) = ctx.input(|i| {
            let mut rating = None;
            if !i.modifiers.any() {
                for (key, r) in RATING_KEYS {
                    if i.key_pressed(key) {
                        rating = Some(r);
                    }
                }
            }
            (
                i.modifiers.command && i.key_pressed(Key::A),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Delete),
                !i.modifiers.any() && i.key_pressed(Key::F),
                i.key_pressed(Key::F5),
                rating,
            )
        });
        if all {
            self.selection = self.view.iter().map(|&i| self.entries[i].id).collect();
        }
        if esc {
            self.selection.clear();
        }
        if rescan {
            actions.push(Action::Rescan);
        }
        if self.selection.is_empty() {
            return;
        }
        if enter {
            if let Some(pos) = self.first_selected_pos() {
                actions.push(Action::OpenViewer { pos, play: false });
            }
        }
        if del {
            actions.push(Action::ShowDialog(Dialog::ConfirmDelete(
                self.selected_ids(),
            )));
        }
        if fav {
            actions.push(Action::ToggleFav(self.selected_ids()));
        }
        if let Some(r) = rating {
            actions.push(Action::SetRating(self.selected_ids(), r));
        }
    }

    fn ui_grid(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.root.is_none() && self.scan.is_none() {
                self.ui_welcome(ui, actions);
                return;
            }
            if self.view.is_empty() {
                ui.centered_and_justified(|ui| {
                    if self.scan.is_some() {
                        ui.label(RichText::new("Escaneando la carpeta…").size(18.0).weak());
                    } else {
                        ui.label(
                            RichText::new("No hay imágenes que mostrar aquí")
                                .size(18.0)
                                .weak(),
                        );
                    }
                });
                return;
            }

            let spacing = 6.0;
            let wanted_w = self.store.settings.thumb_size;
            let label_h = if self.store.settings.show_names {
                18.0
            } else {
                0.0
            };
            let avail = ui.available_width() - 14.0; // hueco para la barra de desplazamiento
            let cols = (((avail + spacing) / (wanted_w + spacing)).floor() as usize).max(1);
            // Reparte el ancho sobrante para que la cuadrícula quede justificada.
            let cell_w = ((avail - spacing * (cols as f32 - 1.0)) / cols as f32).floor();
            let cell = vec2(cell_w, cell_w + label_h);
            let rows = self.view.len().div_ceil(cols);

            ui.spacing_mut().item_spacing = Vec2::splat(spacing);
            let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
            if let Some(id) = self.scroll_to.take() {
                if let Some(pos) = self.view.iter().position(|&i| self.entries[i].id == id) {
                    let y = (pos / cols) as f32 * (cell.y + spacing);
                    let centered = y - (ui.available_height() - cell.y) / 2.0;
                    area = area.vertical_scroll_offset(centered.max(0.0));
                }
            }

            let mut wanted: Vec<ThumbJob> = Vec::new();
            area.show_rows(ui, cell.y, rows, |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        for col in 0..cols {
                            let pos = row * cols + col;
                            if pos >= self.view.len() {
                                break;
                            }
                            self.draw_cell(ui, pos, cell, &mut wanted, actions);
                        }
                    });
                }
            });
            self.thumb_loader.set_visible(wanted);
        });
    }

    fn ui_welcome(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(RichText::new("🖼").size(64.0));
            ui.add_space(8.0);
            ui.heading("Galería");
            ui.add_space(4.0);
            ui.label("Elige una carpeta: se cargarán todas sus imágenes y las de sus subcarpetas.");
            ui.add_space(14.0);
            if ui
                .button(RichText::new("📂 Abrir carpeta").size(17.0))
                .clicked()
            {
                actions.push(Action::PickFolder);
            }
            ui.add_space(8.0);
            ui.label(RichText::new("o arrastra una carpeta a esta ventana").weak());
        });
    }

    fn draw_cell(
        &mut self,
        ui: &mut egui::Ui,
        pos: usize,
        cell: Vec2,
        wanted: &mut Vec<ThumbJob>,
        actions: &mut Vec<Action>,
    ) {
        let entry = &self.entries[self.view[pos]];
        let id = entry.id;
        let (rect, resp) = ui.allocate_exact_size(cell, Sense::click());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let img_rect = Rect::from_min_size(rect.min, Vec2::splat(cell.x));
        let painter = ui.painter().clone();
        painter.rect_filled(img_rect, 6.0, ui.visuals().extreme_bg_color);

        match self.thumbs.get_mut(&id) {
            Some(Thumb::Ready(tex, used)) => {
                *used = self.frame;
                egui::Image::from_texture(&*tex)
                    .uv(cover_uv(tex.size_vec2()))
                    .rounding(6.0)
                    .paint_at(ui, img_rect);
            }
            Some(Thumb::Failed) => {
                painter.text(
                    img_rect.center(),
                    Align2::CENTER_CENTER,
                    "⚠",
                    FontId::proportional(26.0),
                    ui.visuals().weak_text_color(),
                );
            }
            None => wanted.push(thumb_job(entry)),
        }

        let selected = self.selection.contains(&id);
        let fav = self.store.favorites.contains(&entry.key);
        let rating = self.store.ratings.get(&entry.key).copied().unwrap_or(0);
        let hovered = resp.hovered();

        if selected {
            painter.rect_filled(
                img_rect,
                6.0,
                Color32::from_rgba_unmultiplied(70, 140, 255, 45),
            );
            painter.rect_stroke(
                img_rect.shrink(1.5),
                6.0,
                Stroke::new(3.0_f32, Color32::from_rgb(80, 150, 255)),
            );
        } else if hovered {
            painter.rect_stroke(
                img_rect.shrink(0.5),
                6.0,
                Stroke::new(1.0_f32, Color32::from_white_alpha(140)),
            );
        }

        let heart_center = pos2(img_rect.right() - 17.0, img_rect.top() + 17.0);
        let heart_rect = Rect::from_center_size(heart_center, Vec2::splat(26.0));
        if fav || hovered {
            painter.circle_filled(heart_center, 12.0, Color32::from_black_alpha(130));
            painter.text(
                heart_center,
                Align2::CENTER_CENTER,
                "♥",
                FontId::proportional(15.0),
                if fav { HEART } else { Color32::from_white_alpha(200) },
            );
        }
        if rating > 0 {
            let stars = "★".repeat(rating as usize);
            let at = pos2(img_rect.left() + 7.0, img_rect.bottom() - 6.0);
            let font = FontId::proportional(12.0);
            painter.text(
                at + vec2(1.0, 1.0),
                Align2::LEFT_BOTTOM,
                &stars,
                font.clone(),
                Color32::BLACK,
            );
            painter.text(at, Align2::LEFT_BOTTOM, &stars, font, GOLD);
        }
        if cell.y > cell.x {
            let mut job = egui::text::LayoutJob::simple_singleline(
                entry.name.clone(),
                FontId::proportional(12.0),
                ui.visuals().text_color(),
            );
            job.wrap = egui::text::TextWrapping {
                max_width: cell.x - 4.0,
                max_rows: 1,
                break_anywhere: true,
                ..Default::default()
            };
            let galley = ui.fonts(|f| f.layout_job(job));
            painter.galley(
                pos2(rect.left() + 2.0, img_rect.bottom() + 2.0),
                galley,
                ui.visuals().text_color(),
            );
        }

        if hovered {
            resp.clone().on_hover_text_at_pointer(format!(
                "{}\n{} · {}",
                entry.name,
                format_size(entry.size),
                format_date(entry.modified)
            ));
        }

        // --- interacción
        if resp.double_clicked() {
            actions.push(Action::OpenViewer { pos, play: false });
        } else if resp.clicked() {
            let mods = ui.input(|i| i.modifiers);
            let on_heart = resp
                .interact_pointer_pos()
                .is_some_and(|p| heart_rect.contains(p));
            if on_heart {
                actions.push(Action::ToggleFav(vec![id]));
            } else if mods.shift && self.anchor.is_some() {
                let a = self.anchor.unwrap().min(self.view.len() - 1);
                if !mods.command {
                    self.selection.clear();
                }
                for p in a.min(pos)..=a.max(pos) {
                    self.selection.insert(self.entries[self.view[p]].id);
                }
            } else if mods.command {
                if !self.selection.remove(&id) {
                    self.selection.insert(id);
                }
                self.anchor = Some(pos);
            } else {
                self.selection = HashSet::from([id]);
                self.anchor = Some(pos);
            }
        }
        if resp.secondary_clicked() && !self.selection.contains(&id) {
            self.selection = HashSet::from([id]);
            self.anchor = Some(pos);
        }
        resp.context_menu(|ui| {
            let ids = if self.selection.contains(&id) {
                self.selected_ids()
            } else {
                vec![id]
            };
            self.item_menu(ui, pos, &ids, actions);
        });
    }

    fn item_menu(&self, ui: &mut egui::Ui, pos: usize, ids: &[u64], actions: &mut Vec<Action>) {
        let single = ids.len() == 1;
        if !single {
            ui.label(RichText::new(format!("{} fotos", ids.len())).weak());
        }
        if single && ui.button("🖼 Abrir").clicked() {
            actions.push(Action::OpenViewer { pos, play: false });
            ui.close_menu();
        }
        if ui.button("▶ Presentación desde aquí").clicked() {
            actions.push(Action::OpenViewer { pos, play: true });
            ui.close_menu();
        }
        ui.separator();
        let all_fav = ids.iter().all(|id| self.is_fav(*id));
        if ui
            .button(if all_fav {
                "♥ Quitar de favoritas"
            } else {
                "♥ Añadir a favoritas"
            })
            .clicked()
        {
            actions.push(Action::ToggleFav(ids.to_vec()));
            ui.close_menu();
        }
        ui.menu_button("★ Valoración", |ui| {
            for r in (0..=5u8).rev() {
                let label = if r == 0 {
                    "Sin valoración".to_string()
                } else {
                    "★".repeat(r as usize)
                };
                if ui.button(label).clicked() {
                    actions.push(Action::SetRating(ids.to_vec(), r));
                    ui.close_menu();
                }
            }
        });
        ui.menu_button("➕ Añadir a colección", |ui| {
            self.collection_menu(ui, ids, actions);
        });
        if let Source::Collection(name) = &self.source {
            if ui.button("Quitar de esta colección").clicked() {
                actions.push(Action::RemoveFromCollection(name.clone(), ids.to_vec()));
                ui.close_menu();
            }
        }
        if single {
            ui.separator();
            if ui.button("📂 Mostrar en el Explorador").clicked() {
                actions.push(Action::Reveal(ids[0]));
                ui.close_menu();
            }
            if ui.button("Abrir con la aplicación predeterminada").clicked() {
                actions.push(Action::OpenExternal(ids[0]));
                ui.close_menu();
            }
            if ui.button("📋 Copiar ruta").clicked() {
                actions.push(Action::CopyPath(ids[0]));
                ui.close_menu();
            }
        }
        ui.separator();
        if ui.button("🗑 Mover a la papelera…").clicked() {
            actions.push(Action::ShowDialog(Dialog::ConfirmDelete(ids.to_vec())));
            ui.close_menu();
        }
    }

    fn collection_menu(&self, ui: &mut egui::Ui, ids: &[u64], actions: &mut Vec<Action>) {
        for (name, set) in &self.store.collections {
            let all_in = !ids.is_empty()
                && ids
                    .iter()
                    .all(|id| self.entry(*id).is_some_and(|e| set.contains(&e.key)));
            let label = if all_in {
                format!("✔ {name}")
            } else {
                name.clone()
            };
            if ui.button(label).clicked() {
                actions.push(if all_in {
                    Action::RemoveFromCollection(name.clone(), ids.to_vec())
                } else {
                    Action::AddToCollection(name.clone(), ids.to_vec())
                });
                ui.close_menu();
            }
        }
        if !self.store.collections.is_empty() {
            ui.separator();
        }
        if ui.button("➕ Nueva colección…").clicked() {
            actions.push(Action::ShowDialog(Dialog::NewCollection {
                name: String::new(),
                ids: ids.to_vec(),
            }));
            ui.close_menu();
        }
    }

    // -------------------------------------------------------------------- visor

    fn ui_viewer(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if self.view.is_empty() {
            self.close_viewer();
            return;
        }
        let Some(mut v) = self.viewer.take() else {
            return;
        };
        let n = self.view.len();
        v.pos = v.pos.min(n - 1);
        self.ensure_full(v.pos);

        let now = Instant::now();
        let entry_idx = self.view[v.pos];
        let id = self.entries[entry_idx].id;
        let mut nav: Option<Nav> = None;
        let mut close = false;
        let mut toggle_full = false;
        let mut zoom_step = 0.0f32;
        let mut reset_zoom = false;

        // --- teclado
        if !self.dialog_open() && !ctx.wants_keyboard_input() {
            ctx.input(|i| {
                let plain = !i.modifiers.any();
                if i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::PageDown) {
                    nav = Some(Nav::Next);
                }
                if i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::PageUp) {
                    nav = Some(Nav::Prev);
                }
                if i.key_pressed(Key::Home) {
                    nav = Some(Nav::First);
                }
                if i.key_pressed(Key::End) {
                    nav = Some(Nav::Last);
                }
                if i.key_pressed(Key::Space) {
                    v.playing = !v.playing;
                    v.last_advance = now;
                }
                if i.key_pressed(Key::Escape) {
                    close = true;
                }
                if i.key_pressed(Key::F11) {
                    toggle_full = true;
                }
                if i.key_pressed(Key::Delete) {
                    actions.push(Action::ShowDialog(Dialog::ConfirmDelete(vec![id])));
                }
                if i.key_pressed(Key::F1) {
                    actions.push(Action::ShowDialog(Dialog::Help));
                }
                if i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals) {
                    zoom_step = 1.0;
                }
                if i.key_pressed(Key::Minus) {
                    zoom_step = -1.0;
                }
                if plain && i.key_pressed(Key::F) {
                    actions.push(Action::ToggleFav(vec![id]));
                }
                if plain && i.key_pressed(Key::T) {
                    let s = &mut self.store.settings;
                    s.transition = s.transition.next();
                    let label = s.transition.label();
                    self.store_dirty = true;
                    self.toast = Some((format!("Transición: {label}"), now));
                }
                if plain && i.key_pressed(Key::I) {
                    self.store.settings.show_info = !self.store.settings.show_info;
                    self.store_dirty = true;
                }
                if i.key_pressed(Key::R) {
                    let step = if i.modifiers.shift { 3 } else { 1 };
                    let rot = self.rotations.entry(id).or_insert(0);
                    *rot = (*rot + step) % 4;
                    reset_zoom = true;
                }
                if plain {
                    for (key, r) in RATING_KEYS {
                        if i.key_pressed(key) {
                            actions.push(Action::SetRating(vec![id], r));
                        }
                    }
                }
            });
        }
        if close && self.fullscreen {
            // Primer Esc: salir de pantalla completa. Segundo: volver a la cuadrícula.
            close = false;
            toggle_full = true;
            v.playing = false;
        }

        // --- ocultar controles durante la presentación
        let pointer_active = ctx.input(|i| {
            i.pointer.delta() != Vec2::ZERO || i.pointer.any_down() || i.pointer.any_released()
        });
        if pointer_active {
            v.last_mouse = now;
        }
        let show_ui = !v.playing
            || self.dialog_open()
            || now.duration_since(v.last_mouse).as_secs_f32() < UI_HIDE_SECS;
        if !show_ui {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }

        // --- temporizador de la presentación
        let secs = self.store.settings.slideshow_secs.max(0.1);
        let loaded = self.full.contains_key(&id);
        let mut progress = 0.0;
        if v.transition.as_ref().is_some_and(|t| t.progress(now) >= 1.0) {
            v.transition = None;
        }
        if v.transition.is_some() {
            ctx.request_repaint();
        }
        if v.playing {
            // El tiempo de cada foto empieza a contar cuando termina la transición.
            if !loaded || self.dialog_open() || v.transition.is_some() {
                v.last_advance = now;
            } else {
                let elapsed = now.duration_since(v.last_advance).as_secs_f32();
                progress = (elapsed / secs).min(1.0);
                if elapsed >= secs {
                    nav = nav.or(Some(Nav::Auto));
                }
            }
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        let entry = self.entries[entry_idx].clone();
        let is_fav = self.store.favorites.contains(&entry.key);
        let rating = self.store.ratings.get(&entry.key).copied().unwrap_or(0);
        let rot = self.rotations.get(&id).copied().unwrap_or(0);
        let ppp = ctx.pixels_per_point();
        let mut zoom_percent = 100.0;

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Color32::BLACK))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let bg = ui.interact(rect, ui.id().with("viewer_bg"), Sense::click_and_drag());
                let painter = ui.painter().clone();

                // Textura a mostrar: la completa o, mientras carga, la miniatura.
                let (tex, orig, is_full) = match self.full.get(&id) {
                    Some(FullState::Ready(t, o)) => {
                        (Some(t.clone()), vec2(o[0] as f32, o[1] as f32), true)
                    }
                    _ => match self.thumbs.get(&id) {
                        // Tamaño ficticio enorme: así la miniatura se ajusta a la ventana.
                        Some(Thumb::Ready(t, _)) => (Some(t.clone()), t.size_vec2() * 64.0, false),
                        _ => (None, Vec2::splat(1.0), false),
                    },
                };

                if let Some(tex) = tex {
                    let disp = if rot % 2 == 1 { vec2(orig.y, orig.x) } else { orig };
                    let fit = (rect.width() / disp.x)
                        .min(rect.height() / disp.y)
                        .min(1.0 / ppp);
                    let max_zoom = (8.0 / ppp / fit).max(1.0);

                    if reset_zoom {
                        v.zoom = 1.0;
                        v.offset = Vec2::ZERO;
                    }
                    // Zoom con la rueda, centrado en el cursor.
                    let (scroll, pinch, hover) = ui.input(|i| {
                        (
                            i.smooth_scroll_delta.y,
                            i.zoom_delta(),
                            i.pointer.hover_pos(),
                        )
                    });
                    let mut factor = 1.0;
                    if bg.hovered() || bg.dragged() {
                        factor = pinch * (scroll / 180.0).exp();
                    }
                    if zoom_step != 0.0 {
                        factor = 1.25f32.powf(zoom_step);
                    }
                    let mut focus = hover.map(|p| p - rect.center());
                    if zoom_step != 0.0 {
                        focus = None;
                    }
                    if bg.double_clicked() {
                        let one_to_one = 1.0 / ppp / fit;
                        factor = if v.zoom > 1.01 || one_to_one <= 1.01 {
                            1.0 / v.zoom
                        } else {
                            one_to_one / v.zoom
                        };
                    }
                    if factor != 1.0 {
                        let old = v.zoom;
                        v.zoom = (v.zoom * factor).clamp(1.0, max_zoom);
                        let ratio = v.zoom / old;
                        let c = focus.unwrap_or(Vec2::ZERO);
                        v.offset = c - (c - v.offset) * ratio;
                    }
                    if bg.dragged() {
                        v.offset += bg.drag_delta();
                    }
                    let scale = fit * v.zoom;
                    let max_off = ((disp * scale - rect.size()) / 2.0).max(Vec2::ZERO);
                    v.offset = v.offset.clamp(-max_off, max_off);
                    zoom_percent = scale * ppp * 100.0;

                    let img_rect =
                        Rect::from_center_size(rect.center() + v.offset, orig * scale);
                    let frame = Frame {
                        tex,
                        rect: img_rect,
                        rot,
                    };
                    match &v.transition {
                        Some(tr) => {
                            transition::paint(&painter, rect, tr, Some(&frame), tr.progress(now))
                        }
                        None => transition::paint_frame(&painter, &frame, img_rect, 1.0, 0.0),
                    }
                    v.last_frame = Some(frame);

                    if v.zoom > 1.01 {
                        ctx.set_cursor_icon(if bg.dragged() {
                            egui::CursorIcon::Grabbing
                        } else {
                            egui::CursorIcon::Grab
                        });
                    }
                    if !is_full {
                        if let Some(FullState::Failed(err)) = self.full.get(&id) {
                            viewer_message(&painter, rect, &format!("⚠ No se pudo abrir\n{err}"));
                        } else {
                            ui.put(
                                Rect::from_center_size(rect.center(), Vec2::splat(36.0)),
                                egui::Spinner::new().size(36.0),
                            );
                        }
                    }
                } else if let Some(FullState::Failed(err)) = self.full.get(&id) {
                    v.last_frame = None;
                    viewer_message(&painter, rect, &format!("⚠ No se pudo abrir\n{err}"));
                } else {
                    // La nueva aún no está: la anterior sigue saliendo con su efecto.
                    if let Some(tr) = &v.transition {
                        transition::paint(&painter, rect, tr, None, tr.progress(now));
                    }
                    v.last_frame = None;
                    ui.put(
                        Rect::from_center_size(rect.center(), Vec2::splat(36.0)),
                        egui::Spinner::new().size(36.0),
                    );
                }

                // Barra de progreso de la presentación.
                if v.playing {
                    let bar = Rect::from_min_max(
                        pos2(rect.left(), rect.bottom() - 3.0),
                        pos2(rect.left() + rect.width() * progress, rect.bottom()),
                    );
                    painter.rect_filled(bar, 0.0, Color32::from_white_alpha(150));
                }
                if let Some((text, at)) = &self.toast {
                    if at.elapsed().as_secs_f32() < 2.5 {
                        let p = pos2(rect.center().x, rect.bottom() - 70.0);
                        let galley = painter.layout_no_wrap(
                            text.clone(),
                            FontId::proportional(15.0),
                            Color32::WHITE,
                        );
                        let r = Rect::from_center_size(p, galley.size() + vec2(24.0, 12.0));
                        painter.rect_filled(r, 8.0, Color32::from_black_alpha(190));
                        painter.galley(r.min + vec2(12.0, 6.0), galley, Color32::WHITE);
                    }
                }
                if !show_ui {
                    return;
                }

                // ---------------- barra superior
                let top = Rect::from_min_size(rect.min, vec2(rect.width(), 42.0));
                let bottom = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 46.0), rect.max);
                if ui.input(|i| {
                    i.pointer
                        .hover_pos()
                        .is_some_and(|p| top.contains(p) || bottom.contains(p))
                }) {
                    v.last_mouse = now;
                }
                painter.rect_filled(top, 0.0, Color32::from_black_alpha(175));
                ui.allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(top.shrink2(vec2(10.0, 6.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        if ui.button("⬅ Volver").on_hover_text("Esc").clicked() {
                            close = true;
                        }
                        ui.label(
                            RichText::new(format!("{} / {}", v.pos + 1, n))
                                .color(Color32::from_gray(170)),
                        );
                        ui.label(RichText::new(&entry.name).strong().color(Color32::WHITE));

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .button(if self.fullscreen { "🗗" } else { "⛶" })
                                .on_hover_text("Pantalla completa (F11)")
                                .clicked()
                            {
                                toggle_full = true;
                            }
                            if ui
                                .button("🗑")
                                .on_hover_text("Mover a la papelera (Supr)")
                                .clicked()
                            {
                                actions.push(Action::ShowDialog(Dialog::ConfirmDelete(vec![id])));
                            }
                            if ui
                                .button("📂")
                                .on_hover_text("Mostrar en el Explorador")
                                .clicked()
                            {
                                actions.push(Action::Reveal(id));
                            }
                            if ui
                                .selectable_label(self.store.settings.show_info, "ℹ")
                                .on_hover_text("Información (I)")
                                .clicked()
                            {
                                self.store.settings.show_info = !self.store.settings.show_info;
                                self.store_dirty = true;
                            }
                            if ui.button("⟳").on_hover_text("Girar a la derecha (R)").clicked() {
                                let r = self.rotations.entry(id).or_insert(0);
                                *r = (*r + 1) % 4;
                                v.zoom = 1.0;
                                v.offset = Vec2::ZERO;
                            }
                            if ui
                                .button("⟲")
                                .on_hover_text("Girar a la izquierda (Mayús+R)")
                                .clicked()
                            {
                                let r = self.rotations.entry(id).or_insert(0);
                                *r = (*r + 3) % 4;
                                v.zoom = 1.0;
                                v.offset = Vec2::ZERO;
                            }
                            ui.menu_button("➕ Colección", |ui| {
                                self.collection_menu(ui, &[id], actions);
                            });
                            ui.separator();
                            ui.scope(|ui| {
                                ui.spacing_mut().item_spacing.x = 1.0;
                                for star in (1..=5u8).rev() {
                                    let text = RichText::new(if star <= rating { "★" } else { "☆" })
                                        .size(18.0)
                                        .color(GOLD);
                                    if ui
                                        .add(egui::Button::new(text).frame(false))
                                        .on_hover_text(format!("Valoración: {star} (tecla {star})"))
                                        .clicked()
                                    {
                                        let new = if rating == star { 0 } else { star };
                                        actions.push(Action::SetRating(vec![id], new));
                                    }
                                }
                            });
                            let heart = RichText::new("♥").size(18.0).color(if is_fav {
                                HEART
                            } else {
                                Color32::from_gray(150)
                            });
                            if ui
                                .add(egui::Button::new(heart).frame(false))
                                .on_hover_text("Favorita (F)")
                                .clicked()
                            {
                                actions.push(Action::ToggleFav(vec![id]));
                            }
                        });
                    },
                );

                // ---------------- barra inferior
                painter.rect_filled(bottom, 0.0, Color32::from_black_alpha(175));
                ui.allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(bottom.shrink2(vec2(10.0, 8.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        if ui.button("⏮").on_hover_text("Anterior (←)").clicked() {
                            nav = Some(Nav::Prev);
                        }
                        let play = if v.playing { "⏸ Pausa" } else { "▶ Reproducir" };
                        if ui.button(play).on_hover_text("Espacio").clicked() {
                            v.playing = !v.playing;
                            v.last_advance = now;
                        }
                        if ui.button("⏭").on_hover_text("Siguiente (→)").clicked() {
                            nav = Some(Nav::Next);
                        }
                        ui.separator();

                        let s = &mut self.store.settings;
                        let before = (s.slideshow_secs, s.slideshow_random, s.slideshow_loop);
                        ui.label("Velocidad:");
                        egui::ComboBox::from_id_salt("speed")
                            .selected_text(speed_label(s.slideshow_secs))
                            .width(74.0)
                            .show_ui(ui, |ui| {
                                for secs in SPEEDS {
                                    ui.selectable_value(
                                        &mut s.slideshow_secs,
                                        secs,
                                        speed_label(secs),
                                    );
                                }
                            });
                        ui.toggle_value(&mut s.slideshow_random, "🔀 Aleatorio")
                            .on_hover_text("Saltar a una foto al azar en cada cambio");
                        ui.toggle_value(&mut s.slideshow_loop, "🔁 Bucle")
                            .on_hover_text("Volver a empezar al llegar al final");
                        ui.separator();

                        let before_tr = (s.transition, s.transition_secs);
                        ui.label("Transición:");
                        egui::ComboBox::from_id_salt("transition")
                            .selected_text(s.transition.label())
                            .width(130.0)
                            .show_ui(ui, |ui| {
                                for kind in TransitionKind::ALL {
                                    ui.selectable_value(&mut s.transition, kind, kind.label());
                                }
                            })
                            .response
                            .on_hover_text("Efecto al cambiar de foto (T)");
                        if s.transition != TransitionKind::None {
                            egui::ComboBox::from_id_salt("transition_secs")
                                .selected_text(secs_label(s.transition_secs))
                                .width(58.0)
                                .show_ui(ui, |ui| {
                                    for secs in TRANSITION_SECS {
                                        ui.selectable_value(
                                            &mut s.transition_secs,
                                            secs,
                                            secs_label(secs),
                                        );
                                    }
                                })
                                .response
                                .on_hover_text("Duración de la transición");
                        }
                        if before != (s.slideshow_secs, s.slideshow_random, s.slideshow_loop)
                            || before_tr != (s.transition, s.transition_secs)
                        {
                            self.store_dirty = true;
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Ajustar").clicked() {
                                v.zoom = 1.0;
                                v.offset = Vec2::ZERO;
                            }
                            ui.label(
                                RichText::new(format!("{zoom_percent:.0} %"))
                                    .color(Color32::from_gray(190)),
                            );
                            ui.label(RichText::new("🔍").color(Color32::from_gray(190)));
                        });
                    },
                );

                // ---------------- flechas laterales
                let arrow = vec2(44.0, 72.0);
                for (x, text, target) in [
                    (rect.left() + 8.0 + arrow.x / 2.0, "‹", Nav::Prev),
                    (rect.right() - 8.0 - arrow.x / 2.0, "›", Nav::Next),
                ] {
                    let r = Rect::from_center_size(pos2(x, rect.center().y), arrow);
                    let button = egui::Button::new(RichText::new(text).size(34.0))
                        .fill(Color32::from_black_alpha(110));
                    if n > 1 && ui.put(r, button).clicked() {
                        nav = Some(target);
                    }
                }

                // ---------------- panel de información
                if self.store.settings.show_info {
                    let info = Rect::from_min_size(
                        pos2(rect.right() - 300.0, top.bottom() + 10.0),
                        vec2(290.0, 250.0),
                    );
                    painter.rect_filled(info, 8.0, Color32::from_black_alpha(205));
                    ui.allocate_new_ui(
                        egui::UiBuilder::new().max_rect(info.shrink(12.0)),
                        |ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                            let dims = match self.full.get(&id) {
                                Some(FullState::Ready(_, o)) => {
                                    let mp = o[0] as f64 * o[1] as f64 / 1e6;
                                    format!("{} × {} px  ({mp:.1} MP)", o[0], o[1])
                                }
                                _ => "…".to_string(),
                            };
                            let folder = entry
                                .path
                                .parent()
                                .map(|p| p.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let colls: Vec<&str> = self
                                .store
                                .collections
                                .iter()
                                .filter(|(_, set)| set.contains(&entry.key))
                                .map(|(name, _)| name.as_str())
                                .collect();
                            let rows = [
                                ("Nombre", entry.name.clone()),
                                ("Carpeta", folder),
                                ("Dimensiones", dims),
                                ("Tamaño", format_size(entry.size)),
                                ("Modificada", format_date(entry.modified)),
                                ("Tipo", entry.ext.to_uppercase()),
                                (
                                    "Colecciones",
                                    if colls.is_empty() {
                                        "—".to_string()
                                    } else {
                                        colls.join(", ")
                                    },
                                ),
                            ];
                            for (label, value) in rows {
                                ui.label(
                                    RichText::new(label)
                                        .small()
                                        .color(Color32::from_gray(150)),
                                );
                                ui.label(RichText::new(value).color(Color32::WHITE));
                                ui.add_space(2.0);
                            }
                        },
                    );
                }
            });

        // --- aplicar navegación
        if toggle_full {
            let on = !self.fullscreen;
            self.set_fullscreen(on);
        }
        if let Some(nav) = nav {
            let dir = match nav {
                Nav::Prev | Nav::First => -1.0,
                Nav::Next | Nav::Last | Nav::Auto => 1.0,
            };
            let target = match nav {
                Nav::Next => Some((v.pos + 1) % n),
                Nav::Prev => Some((v.pos + n - 1) % n),
                Nav::First => Some(0),
                Nav::Last => Some(n - 1),
                Nav::Auto => {
                    if self.store.settings.slideshow_random && n > 1 {
                        // Cualquier posición salvo la actual.
                        let step = 1 + (self.next_rand() % (n as u64 - 1)) as usize;
                        Some((v.pos + step) % n)
                    } else if v.pos + 1 < n {
                        Some(v.pos + 1)
                    } else if self.store.settings.slideshow_loop && n > 1 {
                        Some(0)
                    } else {
                        v.playing = false;
                        None
                    }
                }
            };
            if let Some(target) = target.filter(|&t| t != v.pos) {
                let kind = match self.store.settings.transition {
                    TransitionKind::Random => {
                        let effects = TransitionKind::EFFECTS;
                        effects[(self.next_rand() % effects.len() as u64) as usize]
                    }
                    kind => kind,
                };
                v.transition = match (kind, v.last_frame.take()) {
                    (TransitionKind::None, _) | (_, None) => None,
                    (kind, Some(from)) => Some(Transition {
                        from,
                        kind,
                        dir,
                        seed: self.next_rand(),
                        start: now,
                        secs: self.store.settings.transition_secs,
                    }),
                };
                v.pos = target;
                v.zoom = 1.0;
                v.offset = Vec2::ZERO;
            }
            v.last_advance = now;
        }

        self.viewer = Some(v);
        if close {
            self.close_viewer();
        }
    }

    // ----------------------------------------------------------------- diálogos

    fn ui_dialogs(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !self.dialog_open() {
            return;
        }
        let mut dialog = std::mem::replace(&mut self.dialog, Dialog::None);
        let (esc, enter) =
            ctx.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter)));
        let mut keep = !esc;

        match &mut dialog {
            Dialog::None => {}
            Dialog::ConfirmDelete(ids) => {
                modal(ctx, "Mover a la papelera", |ui| {
                    if ids.len() == 1 {
                        let name = self.entry(ids[0]).map_or("", |e| e.name.as_str());
                        ui.label(format!("¿Mover «{name}» a la papelera de reciclaje?"));
                    } else {
                        ui.label(format!(
                            "¿Mover {} fotos a la papelera de reciclaje?",
                            ids.len()
                        ));
                    }
                    ui.label(RichText::new("Podrás restaurarlas desde la papelera.").weak());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("🗑 Mover a la papelera").clicked() || enter {
                            actions.push(Action::Delete(ids.clone()));
                            keep = false;
                        }
                        if ui.button("Cancelar").clicked() {
                            keep = false;
                        }
                    });
                });
            }
            Dialog::NewCollection { name, ids } => {
                modal(ctx, "Nueva colección", |ui| {
                    if !ids.is_empty() {
                        ui.label(format!("Se añadirán {} foto(s).", ids.len()));
                    }
                    let edit = ui.add(
                        egui::TextEdit::singleline(name)
                            .hint_text("Nombre de la colección")
                            .desired_width(260.0),
                    );
                    if !edit.has_focus() && !enter {
                        edit.request_focus();
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let valid = !name.trim().is_empty();
                        if (ui.add_enabled(valid, egui::Button::new("Crear")).clicked()
                            || (enter && valid))
                            && keep
                        {
                            actions.push(Action::CreateCollection(name.clone(), ids.clone()));
                            keep = false;
                        }
                        if ui.button("Cancelar").clicked() {
                            keep = false;
                        }
                    });
                });
            }
            Dialog::RenameCollection { old, name } => {
                modal(ctx, "Renombrar colección", |ui| {
                    let edit =
                        ui.add(egui::TextEdit::singleline(name).desired_width(260.0));
                    if !edit.has_focus() && !enter {
                        edit.request_focus();
                    }
                    let taken = name.trim() != old.as_str()
                        && self.store.collections.contains_key(name.trim());
                    if taken {
                        ui.label(
                            RichText::new("Ya existe una colección con ese nombre.")
                                .color(Color32::from_rgb(230, 120, 90)),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let valid = !name.trim().is_empty() && !taken;
                        if (ui
                            .add_enabled(valid, egui::Button::new("Renombrar"))
                            .clicked()
                            || (enter && valid))
                            && keep
                        {
                            actions.push(Action::RenameCollection(old.clone(), name.clone()));
                            keep = false;
                        }
                        if ui.button("Cancelar").clicked() {
                            keep = false;
                        }
                    });
                });
            }
            Dialog::DeleteCollection(name) => {
                modal(ctx, "Eliminar colección", |ui| {
                    ui.label(format!("¿Eliminar la colección «{name}»?"));
                    ui.label(RichText::new("Las fotos no se borran del disco.").weak());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Eliminar").clicked() || enter {
                            actions.push(Action::DeleteCollection(name.clone()));
                            keep = false;
                        }
                        if ui.button("Cancelar").clicked() {
                            keep = false;
                        }
                    });
                });
            }
            Dialog::Help => {
                modal(ctx, "Atajos de teclado", |ui| {
                    egui::Grid::new("help")
                        .num_columns(2)
                        .spacing([24.0, 5.0])
                        .show(ui, |ui| {
                            let rows = [
                                ("CUADRÍCULA", ""),
                                ("Doble clic / Intro", "Abrir la foto"),
                                ("Ctrl + clic, Mayús + clic", "Selección múltiple"),
                                ("Ctrl + A", "Seleccionar todo"),
                                ("Ctrl + F", "Buscar"),
                                ("F5", "Volver a escanear"),
                                ("Clic derecho", "Menú de acciones"),
                                ("VISOR", ""),
                                ("← / →", "Foto anterior / siguiente"),
                                ("Inicio / Fin", "Primera / última"),
                                ("Espacio", "Reproducir / pausar la presentación"),
                                ("Rueda, + / −", "Zoom"),
                                ("Doble clic", "Zoom 100 % / ajustar"),
                                ("R, Mayús + R", "Girar"),
                                ("I", "Panel de información"),
                                ("T", "Cambiar efecto de transición"),
                                ("F11", "Pantalla completa"),
                                ("Esc", "Volver"),
                                ("EN AMBOS", ""),
                                ("F", "Marcar como favorita"),
                                ("1 – 5, 0", "Valorar / quitar valoración"),
                                ("Supr", "Mover a la papelera"),
                            ];
                            for (keys, what) in rows {
                                if what.is_empty() {
                                    ui.label(RichText::new(keys).small().weak());
                                } else {
                                    ui.label(RichText::new(keys).strong());
                                    ui.label(what);
                                }
                                ui.end_row();
                            }
                        });
                    ui.add_space(8.0);
                    if ui.button("Cerrar").clicked() || enter {
                        keep = false;
                    }
                });
            }
        }
        if keep {
            self.dialog = dialog;
        }
    }
}

impl eframe::App for GalleryApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame += 1;
        self.poll_scan();
        self.poll_thumbs();
        self.poll_full();

        // Arrastrar una carpeta (o una foto) a la ventana.
        let dropped = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        if let Some(path) = dropped {
            let dir = if path.is_dir() {
                Some(path)
            } else {
                path.parent().map(Path::to_path_buf)
            };
            if let Some(dir) = dir {
                if self.viewer.is_some() {
                    self.close_viewer();
                }
                self.start_scan(dir);
            }
        }

        if self.view_dirty && self.viewer.is_none() {
            self.rebuild_view();
        }
        if self.counts_dirty {
            self.recount();
        }

        let mut actions = Vec::new();
        if self.viewer.is_some() {
            self.ui_viewer(ctx, &mut actions);
        } else {
            self.grid_shortcuts(ctx, &mut actions);
            self.ui_top(ctx, &mut actions);
            self.ui_status(ctx, &mut actions);
            self.ui_side(ctx, &mut actions);
            self.ui_grid(ctx, &mut actions);
        }
        self.ui_dialogs(ctx, &mut actions);
        for action in actions {
            self.apply(action);
        }

        if self.store_dirty {
            if self.last_save.elapsed() > Duration::from_secs(1) {
                self.store.save();
                self.store_dirty = false;
                self.last_save = Instant::now();
            } else {
                ctx.request_repaint_after(Duration::from_millis(1100));
            }
        }
    }
}

impl Drop for GalleryApp {
    fn drop(&mut self) {
        self.store.save();
    }
}

// ------------------------------------------------------------------- utilidades

const RATING_KEYS: [(Key, u8); 6] = [
    (Key::Num0, 0),
    (Key::Num1, 1),
    (Key::Num2, 2),
    (Key::Num3, 3),
    (Key::Num4, 4),
    (Key::Num5, 5),
];

fn apply_theme(ctx: &egui::Context, dark: bool) {
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
}

fn thumb_job(e: &Entry) -> ThumbJob {
    ThumbJob {
        id: e.id,
        path: e.path.clone(),
        mtime: e.modified,
        size: e.size,
    }
}

/// Recorte UV centrado para que la miniatura llene una celda cuadrada.
fn cover_uv(tex: Vec2) -> Rect {
    let aspect = tex.x / tex.y.max(1.0);
    if aspect > 1.0 {
        let w = 1.0 / aspect;
        Rect::from_min_max(pos2((1.0 - w) / 2.0, 0.0), pos2((1.0 + w) / 2.0, 1.0))
    } else {
        let h = aspect;
        Rect::from_min_max(pos2(0.0, (1.0 - h) / 2.0), pos2(1.0, (1.0 + h) / 2.0))
    }
}

fn speed_label(secs: f32) -> String {
    if secs >= 60.0 {
        format!("{:.0} min", secs / 60.0)
    } else if secs.fract() == 0.0 {
        format!("{secs:.0} s")
    } else {
        format!("{secs:.1} s")
    }
}

const TRANSITION_SECS: [f32; 7] = [0.2, 0.35, 0.5, 0.75, 1.0, 1.5, 2.0];

fn secs_label(secs: f32) -> String {
    let s = format!("{secs:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{} s", s.replace('.', ","))
}

fn viewer_message(painter: &egui::Painter, rect: Rect, text: &str) {
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(16.0),
        Color32::from_gray(200),
    );
}

fn modal(ctx: &egui::Context, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, add);
}

fn reveal_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(dir) = path.parent() {
            let _ = open::that_detached(dir);
        }
    }
}
