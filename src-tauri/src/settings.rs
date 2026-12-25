use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::{error::Result, manifest::legacy, profile::replace};

const FLAGS: &str = "-XX:+UseZGC -XX:+UseCompactObjectHeaders -XX:+AlwaysPreTouch -XX:+UseStringDeduplication";
// Java 8 kennt die anderen nicht und würde gar nicht starten
const LEGACY: &str = "-XX:+UseG1GC -XX:+UseStringDeduplication";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub memory: u32,
    pub language: String,
    pub after: String,
    pub official: String,
    pub program: String,
    pub motion: bool,
    pub instance: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            memory: 0,
            language: String::new(),
            after: "stay".into(),
            official: String::new(),
            program: String::new(),
            motion: true,
            instance: String::new(),
        }
    }
}

impl Settings {
    pub fn load(folder: &Path) -> Self {
        fs::read(folder.join("settings.json")).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
    }

    pub fn save(&self, folder: &Path) -> Result<()> {
        fs::create_dir_all(folder)?;
        let data = serde_json::to_vec_pretty(self).expect("settings");
        Ok(replace(&folder.join("settings.json"), &data)?)
    }

    // Ohne eigene Angabe gelten die Vorgaben, die Minecraft selbst mitbringt
    pub fn java(&self, minecraft: &str) -> Option<String> {
        let flags = if legacy(minecraft) { LEGACY } else { FLAGS };
        (self.memory >= 1024).then(|| format!("-Xmx{}M {flags}", self.memory))
    }
}

// Eigene Argumente des Spielers im Profil sind nicht von hier
pub fn ours(java: &str) -> bool {
    java.starts_with("-Xmx") && (java.ends_with(FLAGS) || java.ends_with(LEGACY))
}
