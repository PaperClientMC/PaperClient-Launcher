use std::{
    collections::BTreeMap,
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    error::Result,
    manifest::{File, Manifest, legacy, plain},
    modrinth::Kind,
    mods::OFF,
    net,
    instances::Own,
    official::Official,
    profile::{self, replace},
    settings::Settings,
};

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct State {
    pub files: BTreeMap<String, String>,
    pub mods: BTreeMap<String, Source>,
    pub shaders: BTreeMap<String, Source>,
}

impl State {
    pub fn of(&mut self, kind: Kind) -> &mut BTreeMap<String, Source> {
        match kind {
            Kind::Mod => &mut self.mods,
            Kind::Shader => &mut self.shaders,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Source {
    pub project: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

pub struct Instance {
    pub root: PathBuf,
}

impl Instance {
    pub fn new(official: &Official, own: &Own) -> Self {
        Self { root: own.folder(&official.data) }
    }

    pub fn mods(&self) -> PathBuf {
        self.root.join("mods")
    }

    pub fn shaders(&self) -> PathBuf {
        self.root.join("shaderpacks")
    }

    pub fn state(&self) -> State {
        let mut state: State = fs::read(self.file()).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default();
        // Von Hand gelöschte Dateien gelten nicht mehr als installiert
        let mods = self.mods();
        state.mods.retain(|file, _| mods.join(file).exists() || mods.join(format!("{file}{OFF}")).exists());
        let shaders = self.shaders();
        state.shaders.retain(|file, _| shaders.join(file).is_file());
        state
    }

    pub fn keep(&self, state: &State) -> Result<()> {
        Ok(replace(&self.file(), &serde_json::to_vec_pretty(state).expect("state"))?)
    }

    pub fn missing<'a>(&self, manifest: &'a Manifest) -> Vec<&'a File> {
        manifest.files.iter().filter(|file| !self.has(file)).collect()
    }

    pub async fn prepare(
        &self,
        official: &Official,
        who: &Own,
        manifest: &Manifest,
        load: &[&File],
        settings: &Settings,
        step: &mut impl FnMut(u64),
    ) -> Result<()> {
        let mut state = self.state();
        let first = state.files.is_empty();
        let mods = self.mods();
        fs::create_dir_all(&mods)?;
        for file in load {
            let target = mods.join(&file.file);
            #[cfg(feature = "dev")]
            if let Some(source) = file.url.strip_prefix("file://") {
                fs::copy(source, &target)?;
                continue;
            }
            net::download(&file.url, &file.sha512, file.size, &target, step).await?;
        }
        let old = std::mem::take(&mut state.files);
        for file in &manifest.files {
            state.files.insert(file.id.clone(), file.file.clone());
        }
        for name in old.values().filter(|name| plain(name) && !state.files.values().any(|now| now == *name)) {
            gone(fs::remove_file(mods.join(name)))?;
        }
        if first {
            self.carry_over(&official.data, legacy(&manifest.minecraft))?;
        }
        self.keep(&state)?;

        let id = manifest.id();
        let version = official.data.join("versions").join(id).join(format!("{id}.json"));
        let wanted = Value::Object(manifest.profile.clone());
        let current = fs::read(&version).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok());
        if current.as_ref() != Some(&wanted) {
            fs::create_dir_all(version.parent().expect("folder"))?;
            replace(&version, wanted.to_string().as_bytes())?;
        }
        let java = settings.java(&manifest.minecraft);
        let all = official.all_profiles();
        let (own, others) = all.split_last().expect("own file");
        for other in others {
            let _ = profile::write(other, who, &self.root, id, java.as_deref());
        }
        profile::write(own, who, &self.root, id, java.as_deref())
    }

    fn file(&self) -> PathBuf {
        self.root.join("launcher.json")
    }

    fn has(&self, file: &File) -> bool {
        let target = self.mods().join(&file.file);
        let Ok(meta) = target.metadata() else { return false };
        #[cfg(feature = "dev")]
        if let Some(source) = file.url.strip_prefix("file://") {
            return fs::metadata(source).is_ok_and(|s| s.len() == meta.len() && s.modified().ok() <= meta.modified().ok());
        }
        meta.len() == file.size && net::sha512(&target).is_ok_and(|hash| hash.eq_ignore_ascii_case(&file.sha512))
    }

    // Beim ersten Mal Steuerung und Serverliste aus dem normalen Minecraft übernehmen
    fn carry_over(&self, data: &Path, legacy: bool) -> io::Result<()> {
        // Die Einstellungen von heute versteht 1.8.9 nicht
        let names: &[&str] = if legacy { &["servers.dat"] } else { &["options.txt", "servers.dat"] };
        for name in names {
            let (from, to) = (data.join(name), self.root.join(name));
            if from.is_file() && !to.exists() {
                replace(&to, &fs::read(from)?)?;
            }
        }
        Ok(())
    }
}

pub fn gone(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sha2::{Digest, Sha512};

    use super::*;
    use crate::{
        mods::{self, tests::jar},
        testing::{Folder, serve},
    };

    fn list(base: &str, version: &str) -> Manifest {
        let data = jar("paperclient", version);
        let file = format!("paperclient-{version}.jar");
        serde_json::from_value(json!({
            "format": 1, "serial": 1, "version": version, "minecraft": "26.4",
            "profile": {"id": "fabric-loader-1-26.4", "inheritsFrom": "26.4"},
            "files": [{"id": "paperclient", "url": format!("{base}/{file}"), "file": file, "size": data.len(), "sha512": net::hex(&Sha512::digest(&data))}],
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn installs_updates_and_repairs() {
        let base = serve(vec![("/paperclient-1.jar", jar("paperclient", "1")), ("/paperclient-2.jar", jar("paperclient", "2"))]).await;
        let folder = Folder::new();
        let official = Official::test(folder.to_path_buf());
        let instance = Instance::new(&official, &Own::default());
        let (one, two) = (list(&base, "1"), list(&base, "2"));
        fs::write(folder.join("options.txt"), "lang:de_de").unwrap();
        let store = folder.join("launcher_profiles_microsoft_store.json");
        fs::write(&store, "{}").unwrap();
        // Eine Mod vor dem ersten Start darf die Übernahme nicht verhindern
        let own = folder.join("zoom.jar");
        fs::write(&own, jar("zoom", "1")).unwrap();
        mods::add(&instance, &[own]).unwrap();
        instance.keep(&State::default()).unwrap();

        let run = async |manifest: &Manifest, load: &[&File]| {
            let mut done = 0;
            instance.prepare(&official, &Own::default(), manifest, load, &Settings::default(), &mut |more| done += more).await.map(|()| done)
        };
        let size = one.files[0].size;
        assert_eq!(run(&one, &instance.missing(&one)).await.unwrap(), size);
        let options = instance.root.join("options.txt");
        assert_eq!(fs::read_to_string(&options).unwrap(), "lang:de_de");
        assert!(folder.join("versions/fabric-loader-1-26.4/fabric-loader-1-26.4.json").exists());
        assert!(profile::exists(&official.profiles(), "paperclient") && profile::exists(&store, "paperclient"));
        assert!(instance.missing(&one).is_empty());

        fs::write(&options, "changed").unwrap();
        run(&two, &instance.missing(&two)).await.unwrap();
        assert_eq!(fs::read_to_string(&options).unwrap(), "changed");
        let names: Vec<_> = mods::list(&instance).unwrap().into_iter().map(|m| (m.file, m.fixed)).collect();
        assert_eq!(names, [("paperclient-2.jar".into(), true), ("zoom.jar".into(), false)]);

        let file = instance.mods().join("paperclient-2.jar");
        fs::write(&file, "damaged").unwrap();
        assert_eq!(instance.missing(&two).len(), 1);
        run(&two, &two.files.iter().collect::<Vec<_>>()).await.unwrap();
        assert!(instance.missing(&two).is_empty());

        // Ohne Verbindung bleibt alles, wie es war
        let gone = list("http://127.0.0.1:9", "3");
        assert_eq!(run(&gone, &instance.missing(&gone)).await.unwrap_err().code, "network");
        assert!(instance.missing(&two).is_empty());
        assert_eq!(instance.state().files["paperclient"], "paperclient-2.jar");
    }

    #[test]
    fn reads_files_from_before_shaders() {
        let folder = Folder::new();
        let instance = Instance { root: folder.join("paperclient") };
        fs::create_dir_all(instance.mods()).unwrap();
        fs::write(instance.mods().join("zoom.jar"), jar("zoom", "1")).unwrap();
        let old = r#"{"files":{"paperclient":"paperclient-1.jar"},"mods":{"zoom.jar":{"project":"zoom","version":"1"}}}"#;
        fs::write(instance.file(), old).unwrap();
        let state = instance.state();
        assert!(state.files.len() == 1 && state.shaders.is_empty() && state.mods["zoom.jar"].project == "zoom");
        instance.keep(&state).unwrap();
        let mut new: Value = serde_json::from_slice(&fs::read(instance.file()).unwrap()).unwrap();
        assert_eq!(new.as_object_mut().unwrap().remove("shaders"), Some(json!({})));
        assert_eq!(new, serde_json::from_str::<Value>(old).unwrap());
    }
}
