use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use crate::transition::TransitionKind;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey {
    Name,
    Date,
    Size,
    Type,
    Folder,
    Random,
}

impl SortKey {
    pub const ALL: [SortKey; 6] = [
        SortKey::Name,
        SortKey::Date,
        SortKey::Size,
        SortKey::Type,
        SortKey::Folder,
        SortKey::Random,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "Nombre",
            SortKey::Date => "Fecha",
            SortKey::Size => "Tamaño",
            SortKey::Type => "Tipo",
            SortKey::Folder => "Carpeta",
            SortKey::Random => "Aleatorio",
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub thumb_size: f32,
    pub sort: SortKey,
    pub descending: bool,
    pub show_names: bool,
    pub dark: bool,
    pub show_info: bool,
    pub slideshow_secs: f32,
    pub slideshow_random: bool,
    pub slideshow_loop: bool,
    pub transition: TransitionKind,
    pub transition_secs: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            thumb_size: 170.0,
            sort: SortKey::Name,
            descending: false,
            show_names: false,
            dark: true,
            show_info: false,
            slideshow_secs: 3.0,
            slideshow_random: false,
            slideshow_loop: true,
            transition: TransitionKind::Fade,
            transition_secs: 0.5,
        }
    }
}

/// Todo lo que se guarda entre sesiones. Las fotos se identifican por su ruta absoluta.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Store {
    pub last_root: Option<PathBuf>,
    pub favorites: BTreeSet<String>,
    pub collections: BTreeMap<String, BTreeSet<String>>,
    pub ratings: HashMap<String, u8>,
    pub settings: Settings,
}

fn data_file() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("GaleriaRust")
        .join("datos.json")
}

pub fn thumb_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("GaleriaRust")
        .join("miniaturas")
}

impl Store {
    pub fn load() -> Self {
        std::fs::read(data_file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let file = data_file();
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let tmp = file.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &file);
            }
        }
    }
}
