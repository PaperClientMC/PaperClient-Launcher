use std::{
    fs,
    io::{BufReader, ErrorKind, Read},
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use serde_json::Value;
use zip::ZipArchive;

use crate::{
    error::{Problem, Result},
    instance::{Instance, gone},
    manifest::plain,
    shaders,
};

pub const OFF: &str = ".disabled";

#[derive(Debug, Serialize)]
pub struct Mod {
    pub file: String,
    pub id: String,
    pub name: String,
    pub version: String,
    pub text: String,
    pub icon: Option<String>,
    pub enabled: bool,
    pub fixed: bool,
    pub project: Option<String>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Added {
    pub mods: usize,
    pub shaders: usize,
}

pub fn list(instance: &Instance) -> Result<Vec<Mod>> {
    let state = instance.state();
    let mut all = Vec::new();
    for (path, file, enabled) in files(instance)? {
        let about = about(&path).unwrap_or_default();
        all.push(Mod {
            enabled,
            fixed: state.files.values().any(|f| *f == file),
            project: state.mods.get(&file).map(|source| source.project.clone()),
            name: if about.name.is_empty() { file.clone() } else { about.name },
            id: about.id,
            version: about.version,
            text: about.text,
            icon: about.icon,
            file,
        });
    }
    all.sort_by_key(|m| (!m.fixed, m.id != "paperclient", m.name.to_lowercase()));
    Ok(all)
}

// Datei, Kennung und ob sie an ist, ohne die Symbole auszupacken
pub fn ids(instance: &Instance) -> Result<Vec<(String, String, bool)>> {
    let id = |path: &Path| Some(json(&mut open(path)?)?.get("id")?.as_str()?.trim().to_owned());
    Ok(files(instance)?.into_iter().filter_map(|(path, file, on)| Some((file, id(&path)?, on))).collect())
}

fn files(instance: &Instance) -> Result<Vec<(PathBuf, String, bool)>> {
    let mut all = Vec::new();
    for (path, name) in entries(&instance.mods())? {
        let file = name.strip_suffix(OFF).unwrap_or(&name);
        if file.ends_with(".jar") && path.is_file() {
            all.push((path, file.to_owned(), name == file));
        }
    }
    Ok(all)
}

pub fn entries(folder: &Path) -> Result<Vec<(PathBuf, String)>> {
    match fs::read_dir(folder) {
        Ok(all) => Ok(all.flatten().filter_map(|entry| Some((entry.path(), entry.file_name().into_string().ok()?))).collect()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

pub fn active(instance: &Instance) -> usize {
    let files = fs::read_dir(instance.mods()).into_iter().flatten().flatten();
    files.filter(|entry| entry.file_name().to_string_lossy().ends_with(".jar")).count()
}

pub fn toggle(instance: &Instance, file: &str, on: bool) -> Result<()> {
    let (active, off) = places(instance, file)?;
    let (from, to) = if on { (off, active) } else { (active, off) };
    if from.exists() {
        fs::rename(from, to)?;
    }
    Ok(())
}

pub fn remove(instance: &Instance, file: &str) -> Result<()> {
    let (active, off) = places(instance, file)?;
    gone(fs::remove_file(active))?;
    gone(fs::remove_file(off))?;
    let mut state = instance.state();
    if state.mods.remove(file).is_some() {
        instance.keep(&state)?;
    }
    Ok(())
}

pub fn add(instance: &Instance, paths: &[PathBuf]) -> Result<Added> {
    let (mut found, mut packs) = (Vec::new(), Vec::new());
    for path in paths {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if path.is_file() && shaders::real(path) {
            packs.push((path, safe(&name)));
            continue;
        }
        let about = about(path).filter(|_| name.ends_with(".jar")).ok_or_else(|| Problem::new("not_a_mod", &name))?;
        found.push((path, safe(&name), about.id));
    }
    let mods = instance.mods();
    fs::create_dir_all(&mods)?;
    let mut added = Added::default();
    for (path, name, id) in &found {
        let all = list(instance)?;
        // Fabric API und PaperClient bringt der Launcher selbst mit
        if all.iter().any(|m| m.fixed && m.id == *id) {
            continue;
        }
        added.mods += 1;
        // Gleicher Dateiname, aber eine andere Mod
        let taken = all.iter().any(|m| m.file.eq_ignore_ascii_case(name) && m.id != *id);
        let name = if taken { format!("{}-{name}", safe(id)) } else { name.clone() };
        let (target, off) = places(instance, &name)?;
        if fs::canonicalize(path).ok() == fs::canonicalize(&target).ok() {
            continue;
        }
        let part = target.with_added_extension("part");
        fs::copy(path, &part)?;
        gone(fs::remove_file(off))?;
        fs::rename(part, target)?;
        keep_only(instance, &name)?;
    }
    for (path, name) in &packs {
        shaders::add(instance, path, name)?;
        added.shaders += 1;
    }
    if added == Added::default() && !paths.is_empty() { Err(Problem::new("fixed", "")) } else { Ok(added) }
}

// Ältere Dateien derselben Mod wegräumen
pub fn keep_only(instance: &Instance, file: &str) -> Result<()> {
    let all = list(instance)?;
    let Some(new) = all.iter().find(|m| m.file == file && !m.id.is_empty()) else { return Ok(()) };
    for old in all.iter().filter(|m| m.id == new.id && m.file != new.file && !m.fixed) {
        remove(instance, &old.file)?;
    }
    Ok(())
}

pub fn fixed(instance: &Instance, file: &str) -> bool {
    instance.state().files.values().any(|f| f.eq_ignore_ascii_case(file))
}

pub fn places(instance: &Instance, file: &str) -> Result<(PathBuf, PathBuf)> {
    // Von Hand abgelegte Dateien dürfen heißen, wie sie wollen, nur kein Pfad sein
    if file.contains(['/', '\\', ':']) || !file.ends_with(".jar") {
        return Err(Problem::new("disk", "bad name"));
    }
    if fixed(instance, file) {
        return Err(Problem::new("fixed", file));
    }
    let active = instance.mods().join(file);
    let off = instance.mods().join(format!("{file}{OFF}"));
    Ok((active, off))
}

pub fn safe(name: &str) -> String {
    // Shaderpacks tragen oft Farbcodes im Dateinamen
    let name: String = name.chars().map(|c| if c == '§' || plain(&format!("a{c}a")) { c } else { '_' }).collect();
    name.trim_start_matches('.').to_owned()
}

type Zip = ZipArchive<BufReader<fs::File>>;

#[derive(Default)]
struct About {
    id: String,
    name: String,
    version: String,
    text: String,
    icon: Option<String>,
}

fn about(file: &Path) -> Option<About> {
    let mut zip = open(file)?;
    let json = json(&mut zip)?;
    let get = |key: &str| json.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_owned();
    let icon = match json.get("icon") {
        Some(Value::String(path)) => Some(path.clone()),
        Some(Value::Object(sizes)) => {
            sizes.iter().max_by_key(|(size, _)| size.parse::<u32>().unwrap_or(0)).and_then(|(_, path)| path.as_str()).map(str::to_owned)
        }
        _ => None,
    };
    let icon = icon.and_then(|path| part(&mut zip, path.trim_start_matches("./"), 400 << 10));
    Some(About {
        id: get("id"),
        name: get("name"),
        version: get("version"),
        text: get("description"),
        icon: icon.filter(|data| data.starts_with(b"\x89PNG")).map(|data| format!("data:image/png;base64,{}", STANDARD.encode(data))),
    })
}

pub fn open(file: &Path) -> Option<Zip> {
    ZipArchive::new(BufReader::new(fs::File::open(file).ok()?)).ok()
}

fn json(zip: &mut Zip) -> Option<Value> {
    let (data, forge) = match part(zip, "fabric.mod.json", 1 << 20) {
        Some(data) => (data, false),
        None => (part(zip, "mcmod.info", 1 << 20)?, true),
    };
    // Manche Mods haben echte Zeilenumbrüche im Text, das ist kein gültiges JSON
    let text: String = String::from_utf8_lossy(&data).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let found: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    if !forge {
        return Some(found);
    }
    // Forge 1.8.9 nennt eine Liste, mal mit und mal ohne Hülle
    let mut first = found.get("modList").unwrap_or(&found).get(0)?.clone();
    let all = first.as_object_mut()?;
    for (from, to) in [("modid", "id"), ("logoFile", "icon")] {
        if let Some(value) = all.remove(from) {
            all.insert(to.into(), value);
        }
    }
    Some(first)
}

fn part(zip: &mut Zip, name: &str, limit: u64) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    zip.by_name(name).ok()?.take(limit + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= limit).then_some(data)
}

#[cfg(test)]
pub mod tests {
    use std::io::{Cursor, Write};

    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;
    use crate::{instance::State, testing::Folder};

    pub fn jar(id: &str, version: &str) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("fabric.mod.json", SimpleFileOptions::default()).unwrap();
        write!(zip, "{{\"id\":\"{id}\",\"name\":\"The {id}\",\"version\":\"{version}\",\"description\":\"two\nlines\",\"icon\":{{\"16\":\"a.png\",\"64\":\"b.png\"}}}}").unwrap();
        zip.start_file("b.png", SimpleFileOptions::default()).unwrap();
        zip.write_all(b"\x89PNG1234").unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn setup(folder: &Folder) -> Instance {
        let instance = Instance { root: folder.join("paperclient") };
        fs::create_dir_all(instance.mods()).unwrap();
        fs::write(instance.mods().join("paperclient-1.jar"), jar("paperclient", "1")).unwrap();
        instance.keep(&State { files: [("paperclient".into(), "paperclient-1.jar".into())].into(), ..State::default() }).unwrap();
        instance
    }

    #[test]
    fn reads_and_toggles() {
        let folder = Folder::new();
        let instance = setup(&folder);
        fs::write(instance.mods().join("zoom.jar"), jar("zoom", "2.1")).unwrap();
        fs::write(instance.mods().join("notes.txt"), "x").unwrap();
        let all = list(&instance).unwrap();
        assert_eq!(all.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["paperclient", "zoom"]);
        assert_eq!((all[1].name.as_str(), all[1].text.as_str(), all[1].enabled), ("The zoom", "two lines", true));
        assert!(all[1].icon.as_ref().unwrap().starts_with("data:image/png;base64,"));
        toggle(&instance, "zoom.jar", false).unwrap();
        assert!(!list(&instance).unwrap()[1].enabled);
        assert!(instance.mods().join("zoom.jar.disabled").exists());
        toggle(&instance, "zoom.jar", true).unwrap();
        assert!(list(&instance).unwrap()[1].enabled);
        remove(&instance, "zoom.jar").unwrap();
        assert_eq!(list(&instance).unwrap().len(), 1);
    }

    #[test]
    fn protects_its_own_files_and_folders() {
        let folder = Folder::new();
        let instance = setup(&folder);
        assert_eq!(toggle(&instance, "paperclient-1.jar", false).unwrap_err().code, "fixed");
        assert_eq!(remove(&instance, "paperclient-1.jar").unwrap_err().code, "fixed");
        for bad in ["../../options.jar", "/etc/a.jar", "a\\b.jar", "options.txt", ""] {
            assert!(remove(&instance, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn adds_only_mods_and_replaces_old_versions() {
        let folder = Folder::new();
        let instance = setup(&folder);
        // Doppelpunkte gibt es unter Windows in Dateinamen nicht
        let odd = if cfg!(windows) { "zoom_2.jar" } else { "zoom:2.jar" };
        let (one, two, text) = (folder.join("zoom-1.jar"), folder.join(odd), folder.join("text.jar"));
        fs::write(&one, jar("zoom", "1")).unwrap();
        fs::write(&two, jar("zoom", "2")).unwrap();
        fs::write(&text, "no zip").unwrap();
        assert_eq!(add(&instance, &[one.clone(), text]).unwrap_err().code, "not_a_mod");
        assert_eq!(list(&instance).unwrap().len(), 1);
        add(&instance, &[one]).unwrap();
        add(&instance, &[two]).unwrap();
        let all = list(&instance).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!((all[1].version.as_str(), all[1].file.as_str()), ("2", "zoom_2.jar"));
        let other = folder.join("zoom_2.jar");
        fs::write(&other, jar("other", "1")).unwrap();
        add(&instance, &[other]).unwrap();
        assert_eq!(list(&instance).unwrap().iter().map(|m| m.file.as_str()).collect::<Vec<_>>(), ["paperclient-1.jar", "other-zoom_2.jar", "zoom_2.jar"]);
        let own = folder.join("paperclient-0.jar");
        fs::write(&own, jar("paperclient", "0")).unwrap();
        assert_eq!(add(&instance, &[own.clone()]).unwrap_err().code, "fixed");
        let more = folder.join("more.jar");
        fs::write(&more, jar("more", "1")).unwrap();
        assert_eq!(add(&instance, &[own, more]).unwrap(), Added { mods: 1, shaders: 0 });
        assert_eq!(list(&instance).unwrap().len(), 4);
    }

    #[test]
    fn handles_odd_names() {
        let folder = Folder::new();
        let instance = setup(&folder);
        let name = "my%2Bmod $1;{x}.jar";
        fs::write(instance.mods().join(name), jar("odd", "1")).unwrap();
        toggle(&instance, name, false).unwrap();
        assert!(!list(&instance).unwrap()[1].enabled);
        remove(&instance, name).unwrap();
        assert_eq!(list(&instance).unwrap().len(), 1);
        assert_eq!(remove(&instance, "PaperClient-1.jar").unwrap_err().code, "fixed");
    }
}
