use std::{
    collections::HashSet,
    fs,
    io::{Error, ErrorKind},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{error::Result, profile::replace};

const SMALL: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum App {
    Lunar,
    Laby,
    Minecraft,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    Hud,
    Keys,
    Servers,
    Packs,
    Shaders,
    Screenshots,
}

impl Part {
    fn folder(self) -> Option<&'static str> {
        match self {
            Self::Packs => Some("resourcepacks"),
            Self::Shaders => Some("shaderpacks"),
            Self::Screenshots => Some("screenshots"),
            _ => None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Offer {
    pub part: Part,
    pub count: usize,
    pub bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct Source {
    pub id: String,
    pub app: App,
    pub name: String,
    pub offers: Vec<Offer>,
    #[serde(skip)]
    data: PathBuf,
    #[serde(skip)]
    hud: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Done {
    pub part: Part,
    pub count: usize,
    pub failed: bool,
}

// `minecraft` sind alle möglichen Minecraft-Ordner, der wichtigste zuerst, `root` ist der Spielordner von PaperClient
pub fn find(home: &Path, minecraft: &[PathBuf], root: &Path) -> Vec<Source> {
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    let data: Vec<_> = minecraft
        .iter()
        .filter(|data| data.is_dir() && seen.insert(fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf())))
        .collect();
    let first = data.first().map(|data| data.to_path_buf()).unwrap_or_default();
    for (name, folder) in folders(&home.join(".lunarclient/settings/game")) {
        let hud = folder.join("mods.json");
        if hud.is_file() {
            sources.push(source(App::Lunar, name.clone(), name, first.clone(), Some(hud), root));
        }
    }
    for (index, data) in data.into_iter().enumerate() {
        let laby = ["labymod-neo", "LabyMod"].iter().any(|name| data.join(name).is_dir());
        let app = if laby { App::Laby } else { App::Minecraft };
        sources.push(source(app, index.to_string(), String::new(), data.clone(), None, root));
    }
    sources.retain(|source| !source.offers.is_empty());
    sources
}

pub fn run(source: &Source, parts: &[Part], root: &Path) -> Vec<Done> {
    let wanted = source.offers.iter().map(|offer| offer.part).filter(|part| parts.contains(part));
    wanted
        .map(|part| {
            let result = match part {
                Part::Hud => source.hud.as_deref().map_or(Ok(0), |file| hud(file, root)),
                Part::Keys => keys(&source.data.join("options.txt"), &root.join("options.txt")),
                Part::Servers => servers(&source.data.join("servers.dat"), &root.join("servers.dat")),
                _ => {
                    let folder = part.folder().expect("folder");
                    copy(&source.data.join(folder), &root.join(folder))
                }
            };
            Done { part, count: *result.as_ref().unwrap_or(&0), failed: result.is_err() }
        })
        .collect()
}

fn source(app: App, key: String, name: String, data: PathBuf, hud: Option<PathBuf>, root: &Path) -> Source {
    let mut offers = Vec::new();
    let mut offer = |part, count, bytes| {
        if count > 0 {
            offers.push(Offer { part, count, bytes });
        }
    };
    if let Some(file) = &hud {
        offer(Part::Hud, json(file).map_or(0, |value| modules(&value).len()), 0);
    }
    offer(Part::Keys, small(&data.join("options.txt")).map_or(0, |text| chosen(&text).count()), 0);
    offer(Part::Servers, list(&data.join("servers.dat")).map_or(0, |list| list.len()), 0);
    for part in [Part::Packs, Part::Shaders, Part::Screenshots] {
        let name = part.folder().expect("folder");
        let new = fresh(&data.join(name), &root.join(name));
        offer(part, new.len(), new.iter().map(|path| size(path)).sum());
    }
    Source { id: format!("{app:?}-{key}").to_lowercase(), app, name, offers, data, hud }
}

fn folders(path: &Path) -> Vec<(String, PathBuf)> {
    let mut list: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
        .collect();
    list.sort();
    list
}

fn small(path: &Path) -> Result<String> {
    Ok(String::from_utf8_lossy(&bytes(path)?).into_owned())
}

fn bytes(path: &Path) -> Result<Vec<u8>> {
    if fs::metadata(path)?.len() > SMALL {
        return Err(broken().into());
    }
    Ok(fs::read(path)?)
}

fn json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&bytes(path).ok()?).ok()
}

fn broken() -> Error {
    ErrorKind::InvalidData.into()
}

// Tasten, Maus und Ton. Grafik bleibt, die passt oft nicht zu einer anderen Version
fn chosen(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|line| line.split_once(':')).filter(|(name, value)| {
        if name.starts_with("key_") {
            // Vor 1.13 standen hier Nummern, die heute etwas anderes heißen
            return value.starts_with("key.keyboard.") || value.starts_with("key.mouse.");
        }
        name.starts_with("soundCategory_")
            || ["mouseSensitivity", "fov", "invertYMouse", "invertMouseY", "autoJump", "toggleSprint", "toggleCrouch", "mainHand"].contains(name)
    })
}

fn keys(from: &Path, to: &Path) -> Result<usize> {
    let text = small(from)?;
    let old = match small(to) {
        Ok(old) => old,
        Err(_) if !to.exists() => {
            // Ohne eigene Datei die ganze nehmen, Minecraft hebt sie selbst auf den neuen Stand
            fs::create_dir_all(to.parent().expect("folder"))?;
            replace(to, text.as_bytes())?;
            return Ok(chosen(&text).count());
        }
        Err(error) => return Err(error),
    };
    let mut lines: Vec<String> = old.lines().map(str::to_owned).collect();
    let mut count = 0;
    for (name, value) in chosen(&text) {
        // Was es hier nicht gibt, kennt diese Version nicht
        let Some(line) = lines.iter_mut().find(|line| line.split_once(':').is_some_and(|(known, _)| known == name)) else { continue };
        *line = format!("{name}:{value}");
        count += 1;
    }
    backup(to)?;
    replace(to, (lines.join("\n") + "\n").as_bytes())?;
    Ok(count)
}

fn backup(file: &Path) -> Result<()> {
    if file.is_file() {
        fs::copy(file, file.with_added_extension("before-import"))?;
    }
    Ok(())
}

fn fresh(from: &Path, to: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(from).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_symlink()))
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.') && !to.join(entry.file_name()).exists())
        .map(|entry| entry.path())
        .collect()
}

fn size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    if meta.is_dir() {
        return fs::read_dir(path).into_iter().flatten().flatten().map(|entry| size(&entry.path())).sum();
    }
    if meta.is_file() { meta.len() } else { 0 }
}

fn copy(from: &Path, to: &Path) -> Result<usize> {
    fs::create_dir_all(to)?;
    let new = fresh(from, to);
    for path in &new {
        let target = to.join(path.file_name().expect("name"));
        let temp = target.with_added_extension("part");
        let _ = fs::remove_dir_all(&temp);
        if let Err(error) = tree(path, &temp).and_then(|()| Ok(fs::rename(&temp, &target)?)) {
            let _ = if temp.is_dir() { fs::remove_dir_all(&temp) } else { fs::remove_file(&temp) };
            return Err(error);
        }
    }
    Ok(new.len())
}

fn tree(from: &Path, to: &Path) -> Result<()> {
    let kind = fs::symlink_metadata(from)?;
    if kind.is_file() {
        fs::copy(from, to)?;
    } else if kind.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

pub struct Server {
    pub name: String,
    pub address: String,
    pub icon: String,
    raw: Vec<u8>,
}

// servers.dat ist unkomprimiertes NBT: { servers: [ { ip, name, ... } ] }
pub fn list(path: &Path) -> Result<Vec<Server>> {
    let data = bytes(path)?;
    Ok(parse(&data).ok_or_else(broken)?)
}

fn parse(data: &[u8]) -> Option<Vec<Server>> {
    let mut at = Reader { data, at: 0 };
    if at.byte()? != 10 {
        return None;
    }
    at.text()?;
    loop {
        let kind = at.byte()?;
        if kind == 0 {
            return Some(Vec::new());
        }
        let name = at.text()?;
        if name != b"servers" || kind != 9 {
            at.skip(kind, 0)?;
            continue;
        }
        let inner = at.byte()?;
        let count = at.number()?;
        if count == 0 {
            return Some(Vec::new());
        }
        if inner != 10 {
            return None;
        }
        let mut servers = Vec::new();
        for _ in 0..count {
            let start = at.at;
            let (mut name, mut address, mut icon) = (String::new(), String::new(), String::new());
            loop {
                let kind = at.byte()?;
                if kind == 0 {
                    break;
                }
                let field = match (at.text()?, kind) {
                    (b"ip", 8) => &mut address,
                    (b"name", 8) => &mut name,
                    (b"icon", 8) => &mut icon,
                    _ => {
                        at.skip(kind, 0)?;
                        continue;
                    }
                };
                *field = String::from_utf8_lossy(at.text()?).into_owned();
            }
            servers.push(Server { name, address, icon, raw: data[start..at.at].to_vec() });
        }
        return Some(servers);
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let part = self.data.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(part)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|part| part[0])
    }

    fn number(&mut self) -> Option<usize> {
        let value = i32::from_be_bytes(self.take(4)?.try_into().ok()?);
        Some(value.max(0) as usize)
    }

    fn text(&mut self) -> Option<&'a [u8]> {
        let length = u16::from_be_bytes(self.take(2)?.try_into().ok()?);
        self.take(length.into())
    }

    fn skip(&mut self, kind: u8, depth: u8) -> Option<()> {
        if depth > 32 {
            return None;
        }
        match kind {
            1 => self.take(1).map(drop),
            2 => self.take(2).map(drop),
            3 | 5 => self.take(4).map(drop),
            4 | 6 => self.take(8).map(drop),
            7 | 11 | 12 => {
                let count = self.number()?;
                self.take(count.checked_mul([1, 0, 0, 0, 4, 8][kind as usize - 7])?).map(drop)
            }
            8 => self.text().map(drop),
            9 => {
                let inner = self.byte()?;
                let count = self.number()?;
                if inner == 0 {
                    return Some(());
                }
                (0..count).try_for_each(|_| self.skip(inner, depth + 1))
            }
            10 => loop {
                let kind = self.byte()?;
                if kind == 0 {
                    return Some(());
                }
                self.text()?;
                self.skip(kind, depth + 1)?;
            },
            _ => None,
        }
    }
}

fn servers(from: &Path, to: &Path) -> Result<usize> {
    let mut all = if to.exists() { list(to)? } else { Vec::new() };
    let mut known: HashSet<_> = all.iter().map(|server| server.address.to_lowercase()).collect();
    let before = all.len();
    all.extend(list(from)?.into_iter().filter(|server| !server.address.is_empty() && known.insert(server.address.to_lowercase())));
    let count = all.len() - before;
    if count > 0 {
        let mut data = vec![10, 0, 0, 9, 0, 7];
        data.extend(b"servers");
        data.push(10);
        data.extend((all.len() as i32).to_be_bytes());
        all.iter().for_each(|server| data.extend(&server.raw));
        data.push(0);
        fs::create_dir_all(to.parent().expect("folder"))?;
        backup(to)?;
        replace(to, &data)?;
    }
    Ok(count)
}

const MODULES: [(&str, &str); 15] = [
    ("fps", "fps"),
    ("cps", "cps"),
    ("ping", "ping"),
    ("clock", "clock"),
    ("memory", "memory"),
    ("server_address", "server"),
    ("coordinates", "coords"),
    ("keystrokes", "keys"),
    ("direction_hud", "compass"),
    ("armorstatus", "armor"),
    ("potion_effects", "effects"),
    ("crosshair", "crosshair"),
    ("zoom", "zoom"),
    ("lighting", "fullbright"),
    ("waila", "block_info"),
];

fn modules(value: &Value) -> Map<String, Value> {
    let mut result = Map::new();
    for (name, theirs) in value.as_object().into_iter().flatten() {
        let name = name.to_lowercase();
        let Some((_, ours)) = MODULES.iter().find(|(known, _)| *known == name) else { continue };
        let Some(theirs) = theirs.as_object() else { continue };
        let mut module = Map::new();
        // Neue Profile sagen `enabled`, alte `fps_enabled_bl`. Fehlt beides, gilt deren Standard, den wir nicht kennen
        if let Some(on) = theirs.get("enabled").or_else(|| theirs.get(&format!("{name}_enabled_bl"))).and_then(Value::as_bool) {
            module.insert("enabled".into(), json!(on));
        }
        // Fadenkreuz, Zoom und Helligkeit haben keinen Platz auf dem Bildschirm
        if !["crosshair", "zoom", "fullbright"].contains(ours) {
            place(theirs, &mut module);
        }
        let options = theirs.get("options").and_then(Value::as_object);
        let option = |names: [&str; 2]| names.iter().find_map(|name| options?.get(*name));
        if let Some(on) = option(["background", "background_bl"]).and_then(Value::as_bool) {
            module.insert("background".into(), json!(on));
        }
        if let Some(scale) = option(["scale", "scale_nr"]).and_then(decimal) {
            module.insert("scale".into(), json!(scale.clamp(0.5, 3.0)));
        }
        if *ours == "keys" {
            for (names, own) in [(["keyStrokesClicks", "leftCPS_bl"], "mouse_keys"), (["keyStrokesSpacebar", "spacebar_bl"], "space_key")] {
                if let Some(on) = option(names).and_then(Value::as_bool) {
                    module.insert(own.into(), json!(on));
                }
            }
        }
        if !module.is_empty() {
            result.insert((*ours).into(), Value::Object(module));
        }
    }
    result
}

fn decimal(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.parse().ok()).filter(|number| number.is_finite())
}

fn place(theirs: &Map<String, Value>, module: &mut Map<String, Value>) {
    let Some(corner) = theirs.get("position").and_then(Value::as_str) else { return };
    let corner = corner.to_lowercase().replace('_', "");
    // "bottomcenterleft" und Ähnliches messen von der Mitte aus
    let middle = corner.contains("center") || corner.contains("middle");
    let edge = |low: &str, high: &str| if corner.contains(low) { Some(0) } else if corner.contains(high) { Some(2) } else { None };
    let vertical = edge("top", "bottom");
    let across = if middle && vertical.is_some() { Some(1) } else { edge("left", "right") };
    let (Some(x), Some(y)) = (across, vertical.or(middle.then_some(1))) else { return };
    let offset = |name: &str, anchor: i32| {
        let value = theirs.get(name).and_then(decimal).unwrap_or(0.0);
        let value = if anchor == 2 { -value } else { value };
        if anchor == 1 { value.clamp(-900.0, 900.0) } else { value.clamp(0.0, 900.0) }
    };
    for (name, value) in [("anchor_x", json!(x)), ("anchor_y", json!(y)), ("offset_x", json!(offset("x", x))), ("offset_y", json!(offset("y", y)))] {
        module.insert(name.into(), value);
    }
}

fn hud(from: &Path, root: &Path) -> Result<usize> {
    let new = modules(&json(from).ok_or_else(broken)?);
    let file = root.join("config/paperclient.json");
    let mut config = if file.exists() { json(&file).ok_or_else(broken)? } else { json!({"version": 1}) };
    let all = config.as_object_mut().ok_or_else(broken)?;
    let modules = all.entry("modules").or_insert_with(|| json!({})).as_object_mut().ok_or_else(broken)?;
    let count = new.len();
    for (name, value) in new {
        let module = modules.entry(name).or_insert_with(|| json!({}));
        if let (Some(module), Value::Object(value)) = (module.as_object_mut(), value) {
            module.extend(value);
        }
    }
    fs::create_dir_all(root.join("config"))?;
    backup(&file)?;
    replace(&file, &serde_json::to_vec_pretty(&config).expect("config"))?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    fn write(path: PathBuf, data: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    fn nbt(servers: &[(&str, &str)]) -> Vec<u8> {
        let mut data = vec![10, 0, 0, 9, 0, 7];
        data.extend(b"servers");
        data.push(10);
        data.extend((servers.len() as i32).to_be_bytes());
        for (name, address) in servers {
            for (key, value) in [("name", name), ("ip", address)] {
                data.push(8);
                for text in [key, value] {
                    data.extend((text.len() as u16).to_be_bytes());
                    data.extend(text.as_bytes());
                }
            }
            data.extend([1, 0, 6]);
            data.extend(b"hidden");
            data.extend([0, 0]);
        }
        data.push(0);
        data
    }

    fn part(done: &[Done], part: Part) -> (usize, bool) {
        done.iter().find(|done| done.part == part).map(|done| (done.count, done.failed)).unwrap()
    }

    #[test]
    fn takes_everything_and_keeps_what_was_there() {
        let folder = Folder::new();
        let (home, data, root) = (folder.join("home"), folder.join("mc"), folder.join("mc/paperclient"));
        write(home.join(".lunarclient/settings/game/PvP/mods.json"), r#"{
            "version": 1,
            "FPS": {"x": 70.0, "y": 46.0, "position": "topLeft"},
            "ARMORSTATUS": {"x": -50.0, "y": -48.0, "position": "bottomRight", "enabled": false},
            "KEYSTROKES": {"options": {"keyStrokesClicks": false, "keyStrokesSpacebar": true, "scale": "9"}},
            "HYPIXEL_MOD": {"enabled": true}, "ZOOM": {"panelIndex": 4}}"#);
        write(data.join("options.txt"), "version:3000\nkey_key.jump:key.keyboard.j\nkey_key.attack:17\nkey_key.gone:key.keyboard.g\nfov:0.5\nrenderDistance:32\n");
        write(root.join("options.txt"), "version:4500\nkey_key.jump:key.keyboard.space\nkey_key.attack:key.mouse.left\nfov:0.0\nrenderDistance:8\n");
        write(data.join("servers.dat"), nbt(&[("A", "a.net"), ("B", "B.net"), ("C", "c.net")]));
        write(root.join("servers.dat"), nbt(&[("Mine", "b.net")]));
        write(data.join("resourcepacks/one.zip"), "new");
        write(data.join("resourcepacks/two/pack.mcmeta"), "{}");
        write(data.join("resourcepacks/three.zip"), "theirs");
        write(root.join("resourcepacks/three.zip"), "mine");
        write(root.join("config/paperclient.json"), r##"{"version":1,"accent":3,"modules":{"fps":{"enabled":true,"color":"#ff0000"}}}"##);

        let found = find(&home, &[data.clone(), data.clone()], &root);
        assert_eq!(found.iter().map(|s| (s.id.as_str(), s.app)).collect::<Vec<_>>(), [("lunar-pvp", App::Lunar), ("minecraft-0", App::Minecraft)]);
        let done = run(&found[0], &[Part::Hud, Part::Keys, Part::Servers, Part::Packs, Part::Shaders], &root);
        assert_eq!(part(&done, Part::Hud), (3, false));
        assert_eq!(part(&done, Part::Keys), (2, false));
        assert_eq!(part(&done, Part::Servers), (2, false));
        assert_eq!(part(&done, Part::Packs), (2, false));
        assert_eq!(done.len(), 4);

        let options = fs::read_to_string(root.join("options.txt")).unwrap();
        assert_eq!(options, "version:4500\nkey_key.jump:key.keyboard.j\nkey_key.attack:key.mouse.left\nfov:0.5\nrenderDistance:8\n");
        let names: Vec<_> = list(&root.join("servers.dat")).unwrap().into_iter().map(|s| s.address).collect();
        assert_eq!(names, ["b.net", "a.net", "c.net"]);
        assert_eq!(fs::read_to_string(root.join("resourcepacks/three.zip")).unwrap(), "mine");
        assert!(root.join("resourcepacks/two/pack.mcmeta").is_file() && data.join("resourcepacks/one.zip").is_file());

        let config = json(&root.join("config/paperclient.json")).unwrap();
        assert_eq!(config["accent"], 3);
        assert_eq!(config["modules"]["fps"], json!({"enabled": true, "color": "#ff0000", "anchor_x": 0, "anchor_y": 0, "offset_x": 70.0, "offset_y": 46.0}));
        assert_eq!(config["modules"]["armor"], json!({"enabled": false, "anchor_x": 2, "anchor_y": 2, "offset_x": 50.0, "offset_y": 48.0}));
        assert_eq!(config["modules"]["keys"], json!({"scale": 3.0, "mouse_keys": false, "space_key": true}));
        assert!(root.join("config/paperclient.json.before-import").is_file());

        // Ein zweites Mal bringt nichts doppelt
        let again = find(&home, &[data], &root);
        let done = run(&again[0], &[Part::Servers, Part::Packs], &root);
        assert_eq!(done, [Done { part: Part::Servers, count: 0, failed: false }]);
    }

    #[test]
    fn broken_files_change_nothing() {
        let folder = Folder::new();
        let (data, root) = (folder.join("mc"), folder.join("own"));
        let good = nbt(&[("A", "a.net")]);
        write(data.join("servers.dat"), &good);
        write(root.join("servers.dat"), "not nbt");
        fs::create_dir_all(data.join("labymod-neo")).unwrap();
        let found = find(&folder.join("home"), &[data], &root);
        assert_eq!(found[0].app, App::Laby);
        assert!(run(&found[0], &[Part::Servers], &root)[0].failed);
        assert_eq!(fs::read_to_string(root.join("servers.dat")).unwrap(), "not nbt");
        for end in 0..good.len() {
            let _ = parse(&good[..end]);
        }
        let mut huge = good.clone();
        huge[14..18].copy_from_slice(&i32::MAX.to_be_bytes());
        assert!(parse(&huge).is_none());
    }

    // Echte öffentliche Profile: SAMPLES=<Ordner> cargo test real -- --ignored
    #[test]
    #[ignore]
    fn real() {
        for entry in fs::read_dir(std::env::var("SAMPLES").unwrap()).unwrap().flatten() {
            if let Some(value) = json(&entry.path()) {
                println!("{:?} {}", entry.file_name(), Value::Object(modules(&value)));
            }
        }
    }
}
