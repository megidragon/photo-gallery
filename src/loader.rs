//! Carga de imágenes en hilos de fondo: miniaturas (con caché en disco) e imágenes completas.

use eframe::egui::{self, ColorImage};
use image::{DynamicImage, ImageDecoder};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

use crate::util::fnv1a;

pub const THUMB_PX: u32 = 256;
pub const MAX_FULL_SIDE: u32 = 4096;

/// Decodifica una imagen aplicando la orientación EXIF.
pub fn load_oriented(path: &Path) -> image::ImageResult<DynamicImage> {
    let reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    Ok(img)
}

// ---------------------------------------------------------------- miniaturas

pub struct ThumbJob {
    pub id: u64,
    pub path: PathBuf,
    pub mtime: i64,
    pub size: u64,
}

pub struct ThumbMsg {
    pub generation: u64,
    pub id: u64,
    /// `None` = no se pudo decodificar.
    pub image: Option<ColorImage>,
}

#[derive(Default)]
struct Queues {
    /// Lo que está en pantalla ahora mismo: máxima prioridad.
    visible: VecDeque<ThumbJob>,
    /// Resto de la biblioteca: solo se genera la caché en disco.
    preload: VecDeque<ThumbJob>,
    in_flight: HashSet<u64>,
    generation: u64,
}

struct Shared {
    queues: Mutex<Queues>,
    cv: Condvar,
    cache_dir: PathBuf,
    ctx: egui::Context,
    done: AtomicUsize,
    total: AtomicUsize,
}

pub struct ThumbLoader {
    shared: Arc<Shared>,
    pub rx: Receiver<ThumbMsg>,
}

impl ThumbLoader {
    pub fn new(ctx: egui::Context, cache_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&cache_dir);
        let shared = Arc::new(Shared {
            queues: Mutex::new(Queues::default()),
            cv: Condvar::new(),
            cache_dir,
            ctx,
            done: AtomicUsize::new(0),
            total: AtomicUsize::new(0),
        });
        let (tx, rx) = mpsc::channel();
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        let workers = cores.saturating_sub(1).clamp(2, 8);
        for _ in 0..workers {
            let shared = shared.clone();
            let tx = tx.clone();
            std::thread::spawn(move || thumb_worker(shared, tx));
        }
        Self { shared, rx }
    }

    /// Nueva biblioteca: descarta lo pendiente y encola la precarga completa.
    pub fn reset(&self, generation: u64, preload: Vec<ThumbJob>) {
        let mut q = self.shared.queues.lock().unwrap();
        q.generation = generation;
        q.visible.clear();
        q.in_flight.clear();
        self.shared.done.store(0, Ordering::Relaxed);
        self.shared.total.store(preload.len(), Ordering::Relaxed);
        q.preload = preload.into();
        drop(q);
        self.shared.cv.notify_all();
    }

    /// Sustituye la cola de alta prioridad por lo que falta en pantalla en este fotograma.
    pub fn set_visible(&self, jobs: Vec<ThumbJob>) {
        let mut q = self.shared.queues.lock().unwrap();
        let in_flight = std::mem::take(&mut q.in_flight);
        q.visible = jobs
            .into_iter()
            .filter(|j| !in_flight.contains(&j.id))
            .collect();
        q.in_flight = in_flight;
        let wake = !q.visible.is_empty();
        drop(q);
        if wake {
            self.shared.cv.notify_all();
        }
    }

    /// (hechas, total) de la precarga en disco.
    pub fn progress(&self) -> (usize, usize) {
        (
            self.shared.done.load(Ordering::Relaxed),
            self.shared.total.load(Ordering::Relaxed),
        )
    }
}

fn thumb_worker(shared: Arc<Shared>, tx: Sender<ThumbMsg>) {
    loop {
        let (job, want_pixels, generation) = {
            let mut q = shared.queues.lock().unwrap();
            loop {
                if let Some(j) = q.visible.pop_front() {
                    q.in_flight.insert(j.id);
                    break (j, true, q.generation);
                }
                if let Some(j) = q.preload.pop_front() {
                    break (j, false, q.generation);
                }
                q = shared.cv.wait(q).unwrap();
            }
        };

        let image = make_thumb(&shared.cache_dir, &job, want_pixels);

        if want_pixels {
            shared.queues.lock().unwrap().in_flight.remove(&job.id);
            if tx
                .send(ThumbMsg {
                    generation,
                    id: job.id,
                    image,
                })
                .is_err()
            {
                return;
            }
            shared.ctx.request_repaint();
        } else {
            let same = shared.queues.lock().unwrap().generation == generation;
            if same {
                let done = shared.done.fetch_add(1, Ordering::Relaxed) + 1;
                if done % 25 == 0 || done == shared.total.load(Ordering::Relaxed) {
                    shared.ctx.request_repaint();
                }
            }
        }
    }
}

fn cache_path(dir: &Path, job: &ThumbJob) -> PathBuf {
    let h = fnv1a(&[
        job.path.to_string_lossy().as_bytes(),
        &job.mtime.to_le_bytes(),
        &job.size.to_le_bytes(),
    ]);
    dir.join(format!("{h:016x}.jpg"))
}

fn make_thumb(dir: &Path, job: &ThumbJob, want_pixels: bool) -> Option<ColorImage> {
    let cached = cache_path(dir, job);
    if cached.exists() {
        if !want_pixels {
            return None;
        }
        if let Ok(img) = image::open(&cached) {
            let rgb = img.to_rgb8();
            return Some(ColorImage::from_rgb(
                [rgb.width() as usize, rgb.height() as usize],
                rgb.as_raw(),
            ));
        }
    }

    let img = load_oriented(&job.path).ok()?;
    let rgb = img.thumbnail(THUMB_PX, THUMB_PX).to_rgb8();
    if rgb.width() == 0 || rgb.height() == 0 {
        return None;
    }

    // Escribe a un temporal y renombra, para no dejar JPEG a medias si se cierra la app.
    let tmp = cached.with_extension(format!("{}.tmp", job.id));
    let written = std::fs::File::create(&tmp).ok().and_then(|f| {
        let mut w = std::io::BufWriter::new(f);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, 85)
            .encode_image(&rgb)
            .ok()
    });
    if written.is_some() {
        let _ = std::fs::rename(&tmp, &cached);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }

    want_pixels.then(|| {
        ColorImage::from_rgb(
            [rgb.width() as usize, rgb.height() as usize],
            rgb.as_raw(),
        )
    })
}

// ---------------------------------------------------------- imagen completa

pub struct FullMsg {
    pub id: u64,
    /// Imagen (quizá reducida) y dimensiones originales.
    pub result: Result<(ColorImage, [u32; 2]), String>,
}

pub struct FullLoader {
    tx: Sender<(u64, PathBuf)>,
    pub rx: Receiver<FullMsg>,
    /// Ids que el visor sigue necesitando; lo demás se salta sin decodificar.
    pub wanted: Arc<Mutex<HashSet<u64>>>,
}

impl FullLoader {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, job_rx) = mpsc::channel::<(u64, PathBuf)>();
        let (res_tx, rx) = mpsc::channel();
        let wanted = Arc::new(Mutex::new(HashSet::new()));
        let job_rx = Arc::new(Mutex::new(job_rx));
        for _ in 0..2 {
            let job_rx = job_rx.clone();
            let res_tx = res_tx.clone();
            let wanted = wanted.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || loop {
                let job = job_rx.lock().unwrap().recv();
                let Ok((id, path)) = job else { return };
                if !wanted.lock().unwrap().contains(&id) {
                    continue;
                }
                let result = load_full(&path);
                if res_tx.send(FullMsg { id, result }).is_err() {
                    return;
                }
                ctx.request_repaint();
            });
        }
        Self { tx, rx, wanted }
    }

    pub fn request(&self, id: u64, path: PathBuf) {
        let _ = self.tx.send((id, path));
    }
}

fn load_full(path: &Path) -> Result<(ColorImage, [u32; 2]), String> {
    let img = load_oriented(path).map_err(|e| e.to_string())?;
    let orig = [img.width(), img.height()];
    let img = if img.width().max(img.height()) > MAX_FULL_SIDE {
        img.resize(
            MAX_FULL_SIDE,
            MAX_FULL_SIDE,
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let color = ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    Ok((color, orig))
}
