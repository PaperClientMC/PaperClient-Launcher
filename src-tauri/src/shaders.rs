use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{
    error::{Problem, Result},
    instance::{Instance, Source, gone},
    mods, modrinth, net,
    profile::replace,
};

// Kennung in der JAR und Projekt bei Modrinth
pub const IRIS: (&str, &str) = ("iris", "YL57xq9U");
pub const SODIUM: (&str, &str) = ("sodium", "AANobbMI");
const BLANK: [char; 3] = [' ', '\t', '\x0c'];

#[derive(Debug, Serialize)]
pub struct Shaders {
    pub loader: &'static str,
    pub packs: Vec<Pack>,
}

#[derive(Debug, Serialize)]
pub struct Pack {
    pub file: String,
    pub name: String,
    pub version: Option<String>,
    pub icon: Option<String>,
    pub enabled: bool,
}

pub fn list(instance: &Instance) -> Result<Shaders> {
    let loader = match loader(instance)? {
        [Some(true), Some(true)] => "ready",
        [Some(_), Some(_)] => "off",
        _ => "missing",
    };
    let (on, chosen) = chosen(instance)?;
    let mut shaders = instance.state().shaders;
    let mut packs = Vec::new();
    for (path, file) in mods::entries(&instance.shaders())? {
        if real(&path) {
            let source = shaders.remove(&file);
            packs.push(Pack {
                enabled: loader == "ready" && on && file == chosen,
                name: name(&file, source.as_ref()),
                version: source.as_ref().and_then(|source| source.number.clone()),
                icon: source.and_then(|source| source.icon),
                file,
            });
        }
    }
    packs.sort_by_key(|pack| pack.name.to_lowercase());
    Ok(Shaders { loader, packs })
}

pub fn active(instance: &Instance) -> Option<String> {
    let (on, file) = chosen(instance).ok()?;
    let runs = on && real(&place(instance, &file).ok()?) && ready(instance).ok()?;
    runs.then(|| name(&file, instance.state().shaders.get(&file)))
}

pub async fn turn_on(instance: &Instance, api: &str, minecraft: &str, file: &str) -> Result<()> {
    if !real(&place(instance, file)?) {
        return Err(Problem::new("disk", "not a shader pack"));
    }
    start(instance, api, minecraft).await?;
    choose(instance, Some(file))
}

pub async fn start(instance: &Instance, api: &str, minecraft: &str) -> Result<()> {
    if ready(instance)? {
        return Ok(());
    }
    let loader = modrinth::loader(instance, api, minecraft).await?;
    modrinth::swap(instance, api, &loader, true).await
}

// Nur Iris geht aus, Sodium macht das Spiel auch ohne Shader schneller
pub fn rest(instance: &Instance) -> Result<()> {
    for (file, _, _) in mods::ids(instance)?.iter().filter(|(_, id, on)| id == IRIS.0 && *on) {
        mods::toggle(instance, file, false)?;
    }
    Ok(())
}

pub fn wake(instance: &Instance) -> Result<()> {
    let all = mods::ids(instance)?;
    for (id, _) in [SODIUM, IRIS] {
        if let (None, Some((file, _, _))) = (all.iter().find(|m| m.1 == id && m.2), all.iter().find(|m| m.1 == id)) {
            mods::toggle(instance, file, true)?;
        }
    }
    Ok(())
}

// Iris ohne Sodium lässt das Spiel nicht starten
pub fn settle(instance: &Instance) -> Result<()> {
    if loader(instance)?[1] == Some(true) { Ok(()) } else { rest(instance) }
}

pub fn is_iris(instance: &Instance, file: &str) -> Result<bool> {
    Ok(mods::ids(instance)?.iter().any(|(name, id, _)| name == file && id == IRIS.0))
}

pub fn ready(instance: &Instance) -> Result<bool> {
    Ok(loader(instance)? == [Some(true); 2])
}

pub fn complete(instance: &Instance) -> Result<bool> {
    Ok(loader(instance)?.iter().all(Option::is_some))
}

fn loader(instance: &Instance) -> Result<[Option<bool>; 2]> {
    let all = mods::ids(instance)?;
    Ok([IRIS, SODIUM].map(|(id, _)| all.iter().filter(|m| m.1 == id).map(|m| m.2).max()))
}

pub fn choose(instance: &Instance, file: Option<&str>) -> Result<()> {
    match file {
        Some(file) => write(instance, &[("enableShaders", "true"), ("shaderPack", file)]),
        None => write(instance, &[("enableShaders", "false")]),
    }
}

pub fn remove(instance: &Instance, file: &str) -> Result<()> {
    let path = place(instance, file)?;
    if path.exists() && !real(&path) {
        return Err(Problem::new("disk", "not a shader pack"));
    }
    gone(if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) })?;
    if chosen(instance)? == (true, file.to_owned()) {
        choose(instance, None)?;
    }
    let mut state = instance.state();
    if state.shaders.remove(file).is_some() {
        instance.keep(&state)?;
    }
    Ok(())
}

pub fn add(instance: &Instance, path: &Path, file: &str) -> Result<()> {
    let hash = net::sha512(path)?;
    let (mut name, mut number) = (file.to_owned(), 1);
    // Gleicher Name, anderer Inhalt: beide bleiben
    while place(instance, &name)?.exists() {
        if net::sha512(&place(instance, &name)?).is_ok_and(|now| now == hash) {
            return Ok(());
        }
        number += 1;
        name = format!("{} ({number}).zip", file.trim_end_matches(".zip"));
    }
    // Vergisst, was früher unter dem Namen lag
    let state = instance.state();
    fs::create_dir_all(instance.shaders())?;
    let target = place(instance, &name)?;
    let part = target.with_added_extension("part");
    fs::copy(path, &part)?;
    instance.keep(&state)?;
    Ok(fs::rename(part, target)?)
}

// Neue Version unter neuem Namen: Einstellungen und Auswahl ziehen mit um
pub fn follow(instance: &Instance, old: &str, new: &str) -> Result<()> {
    let [from, to] = [old, new].map(|file| instance.shaders().join(format!("{file}.txt")));
    if from.is_file() && !to.exists() {
        replace(&to, &fs::read(from)?)?;
    }
    if chosen(instance)?.1 == old { write(instance, &[("shaderPack", new)]) } else { Ok(()) }
}

pub fn place(instance: &Instance, file: &str) -> Result<PathBuf> {
    if Path::new(file).file_name() != Some(file.as_ref()) || cfg!(windows) && file.contains(':') {
        return Err(Problem::new("disk", "bad name"));
    }
    Ok(instance.shaders().join(file))
}

// So entscheidet auch Iris: im Ordner nur <Pack>/shaders, in der ZIP in jeder Tiefe
pub fn real(path: &Path) -> bool {
    if path.is_dir() {
        return path.join("shaders").is_dir();
    }
    let inside = |name: &str| {
        let mut parts = name.split('/');
        parts.next_back();
        // Unter assets liegen die Shader von Ressourcenpaketen
        parts.take_while(|part| *part != "assets").any(|part| part == "shaders")
    };
    let zip = path.extension().filter(|ending| *ending == "zip").and_then(|_| mods::open(path));
    zip.is_some_and(|zip| zip.file_names().any(|name| name.is_ok_and(|name| inside(&name))))
}

fn name(file: &str, source: Option<&Source>) -> String {
    if let Some(title) = source.and_then(|source| source.title.clone()) {
        return title;
    }
    let mut parts = file.strip_suffix(".zip").unwrap_or(file).split('§');
    let mut name = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        name.extend(part.chars().skip(1));
    }
    let name = name.replace('_', " ").trim().to_owned();
    if name.is_empty() { file.to_owned() } else { name }
}

fn config(instance: &Instance) -> PathBuf {
    instance.root.join("config/iris.properties")
}

fn text(instance: &Instance) -> Result<String> {
    match fs::read(config(instance)) {
        Ok(data) => Ok(data.into_iter().map(char::from).collect()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error.into()),
    }
}

fn chosen(instance: &Instance) -> Result<(bool, String)> {
    let (mut on, mut file) = (true, String::new());
    for (_, key, value) in lines(&text(instance)?) {
        match key.as_str() {
            "enableShaders" => on = value != "false",
            "shaderPack" => file = value,
            _ => {}
        }
    }
    Ok((on, file))
}

fn write(instance: &Instance, values: &[(&str, &str)]) -> Result<()> {
    let before = text(instance)?;
    let all = lines(&before);
    let mut after = String::new();
    for (line, key, value) in &all {
        match values.iter().find(|(wanted, new)| wanted == key && new != value) {
            Some((_, new)) => {
                let end = &line[line.trim_end_matches(['\r', '\n']).len()..];
                after += &format!("{key}={}{end}", escape(new));
            }
            None => after += line,
        }
    }
    for (key, value) in values.iter().filter(|(wanted, _)| !all.iter().any(|(_, key, _)| key == wanted)) {
        if !after.is_empty() && !after.ends_with('\n') {
            after.push('\n');
        }
        after += &format!("{key}={}\n", escape(value));
    }
    if after == before {
        return Ok(());
    }
    let file = config(instance);
    fs::create_dir_all(file.parent().expect("folder"))?;
    let data: Vec<u8> = after.chars().map(|c| c as u8).collect();
    Ok(replace(&file, &data)?)
}

// Zeile wie sie dasteht, Schlüssel und Wert. Ein \ am Ende setzt sie in der nächsten fort
fn lines(text: &str) -> Vec<(&str, String, String)> {
    let mut all = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let comment = rest.trim_start_matches(BLANK).starts_with(['#', '!']);
        let mut end = 0;
        loop {
            end = rest[end..].find('\n').map_or(rest.len(), |at| end + at + 1);
            let line = rest[..end].trim_end_matches(['\r', '\n']);
            if comment || end == rest.len() || (line.len() - line.trim_end_matches('\\').len()) % 2 == 0 {
                break;
            }
        }
        let (line, next) = rest.split_at(end);
        let (key, value) = if comment { Default::default() } else { pair(line) };
        all.push((line, key, value));
        rest = next;
    }
    all
}

fn pair(line: &str) -> (String, String) {
    let line = line.trim_start_matches(BLANK).trim_end_matches(['\r', '\n']);
    let mut escaped = false;
    let end = line.find(|c| {
        let found = !escaped && (BLANK.contains(&c) || c == '=' || c == ':');
        escaped = c == '\\' && !escaped;
        found
    });
    let (key, value) = line.split_at(end.unwrap_or(line.len()));
    let value = value.trim_start_matches(BLANK);
    (unescape(key), unescape(value.strip_prefix(['=', ':']).unwrap_or(value).trim_start_matches(BLANK)))
}

fn unescape(text: &str) -> String {
    let mut units = Vec::new();
    let mut chars = text.chars();
    while let Some(mut c) = chars.next() {
        if c == '\\' {
            c = match chars.next() {
                Some('u') => {
                    let rest = chars.as_str();
                    if let Some(unit) = rest.get(..4).and_then(|hex| u16::from_str_radix(hex, 16).ok()) {
                        units.push(unit);
                        chars = rest[4..].chars();
                    }
                    continue;
                }
                Some('\r' | '\n') => {
                    chars = chars.as_str().trim_start_matches('\n').trim_start_matches(BLANK).chars();
                    continue;
                }
                Some('t') => '\t',
                Some('n') => '\n',
                Some('r') => '\r',
                Some('f') => '\x0c',
                Some(c) => c,
                None => break,
            };
        }
        units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
    }
    String::from_utf16_lossy(&units)
}

fn escape(value: &str) -> String {
    let mut out = String::new();
    for unit in value.encode_utf16() {
        match u8::try_from(unit).map(char::from) {
            Ok(' ') if out.is_empty() => out += "\\ ",
            Ok(c @ ('\\' | '=' | ':' | '#' | '!')) => out.extend(['\\', c]),
            Ok(c @ ' '..='~') => out.push(c),
            _ => out += &format!("\\u{unit:04X}"),
        }
    }
    out
}

#[cfg(test)]
pub mod tests {
    use std::io::{Cursor, Write};

    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;
    use crate::{
        mods::{Added, tests::jar},
        testing::Folder,
    };

    const ASTRA: &str = "§r§lAstra§4§lLex§r§l_By_LexBoosT_§4§lV93.0§r§l.zip";
    const NOWHERE: &str = "http://127.0.0.1:9";

    pub fn pack(names: &[&str]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for name in names {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(name.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn setup(folder: &Folder) -> Instance {
        let instance = Instance { root: folder.join("paperclient") };
        for folder in [instance.mods(), instance.shaders()] {
            fs::create_dir_all(folder).unwrap();
        }
        fs::write(instance.mods().join("one.jar"), jar("iris", "1")).unwrap();
        fs::write(instance.mods().join("two.jar"), jar("sodium", "1")).unwrap();
        instance
    }

    #[test]
    fn changes_only_two_lines() {
        let folder = Folder::new();
        let instance = setup(&folder);
        let before = "#This file stores configuration options for Iris, such as the currently active shaderpack\n#Tue Dec 22 19:40:10 CET 2026\nallowUnknownShaders=false\ncolorSpace=SRGB\ndisableUpdateMessage=false\nenableDebugOptions=false\nenableShaders=false\nmaxShadowRenderDistance=32\nshaderPack=NeoLux-1.5.1-RELEASE.zip\n";
        let file = config(&instance);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, before).unwrap();
        assert_eq!(chosen(&instance).unwrap(), (false, "NeoLux-1.5.1-RELEASE.zip".into()));
        let time = fs::metadata(&file).unwrap().modified().unwrap();
        choose(&instance, None).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), time);
        choose(&instance, Some(ASTRA)).unwrap();
        let escaped = "\\u00A7r\\u00A7lAstra\\u00A74\\u00A7lLex\\u00A7r\\u00A7l_By_LexBoosT_\\u00A74\\u00A7lV93.0\\u00A7r\\u00A7l.zip";
        let after = before.replace("enableShaders=false", "enableShaders=true").replace("NeoLux-1.5.1-RELEASE.zip", escaped);
        assert_eq!(fs::read_to_string(&file).unwrap(), after);
        assert_eq!(chosen(&instance).unwrap(), (true, ASTRA.into()));
    }

    #[test]
    fn reads_what_java_reads() {
        let folder = Folder::new();
        let instance = setup(&folder);
        let file = config(&instance);
        for name in [" a = b : c # d ! e\\f.zip", "BSL_v10.1.1 + Clrwl_1.0.5.zip", "it's [new] (1).zip", "日本 🌙.zip", ""] {
            let _ = fs::remove_file(&file);
            choose(&instance, Some(name)).unwrap();
            assert_eq!(chosen(&instance).unwrap(), (true, name.into()));
            assert!(fs::read(&file).unwrap().is_ascii());
        }
        fs::write(&file, b"! shaderPack=no\\\r\n  shaderPack : old\\\r\n    name.zip\r\n\r\nother=\xe4\\\nshaderPack=x\nenableShaders false").unwrap();
        assert_eq!(chosen(&instance).unwrap(), (false, "oldname.zip".into()));
        choose(&instance, Some("new.zip")).unwrap();
        let after = b"! shaderPack=no\\\r\nshaderPack=new.zip\r\n\r\nother=\xe4\\\nshaderPack=x\nenableShaders=true";
        assert_eq!(fs::read(&file).unwrap(), after);
    }

    #[tokio::test]
    async fn lists_and_switches() {
        let folder = Folder::new();
        let instance = setup(&folder);
        let packs = instance.shaders();
        fs::write(packs.join(ASTRA), pack(&["shaders/final.fsh"])).unwrap();
        fs::write(packs.join("BSL_v10.1.zip"), pack(&["BSL/shaders/final.fsh"])).unwrap();
        fs::write(packs.join("BSL_v10.1.zip.txt"), "A=1").unwrap();
        fs::write(packs.join("broken.zip"), "no zip").unwrap();
        fs::write(packs.join("deep.zip"), pack(&["a/b/shaders/final.fsh"])).unwrap();
        fs::write(packs.join("textures.zip"), pack(&["shaders", "assets/minecraft/shaders/core/a.fsh"])).unwrap();
        fs::write(packs.join("backslash.zip"), pack(&["shaders\\final.fsh"])).unwrap();
        fs::create_dir_all(packs.join("Complementary_r5 + Euphoria_1/shaders")).unwrap();
        fs::create_dir_all(packs.join("nested/shaders")).unwrap();
        fs::create_dir_all(packs.join("backup/inner/shaders")).unwrap();
        let all = list(&instance).unwrap();
        let names: Vec<_> = all.packs.iter().map(|pack| pack.name.as_str()).collect();
        assert_eq!(names, ["AstraLex By LexBoosT V93.0", "BSL v10.1", "Complementary r5 + Euphoria 1", "deep", "nested"]);
        assert!(all.loader == "ready" && all.packs.iter().all(|pack| !pack.enabled) && active(&instance).is_none());

        mods::toggle(&instance, "one.jar", false).unwrap();
        turn_on(&instance, NOWHERE, "26.4", ASTRA).await.unwrap();
        let on = |instance: &Instance| list(instance).unwrap().packs.into_iter().filter(|pack| pack.enabled).map(|pack| pack.file).collect::<Vec<_>>();
        assert_eq!(on(&instance), [ASTRA]);
        assert_eq!(active(&instance).unwrap(), "AstraLex By LexBoosT V93.0");
        rest(&instance).unwrap();
        assert_eq!((list(&instance).unwrap().loader, active(&instance)), ("off", None));
        assert!(instance.mods().join("two.jar").exists());
        start(&instance, NOWHERE, "26.4").await.unwrap();
        assert_eq!(on(&instance), [ASTRA]);

        turn_on(&instance, NOWHERE, "26.4", "BSL_v10.1.zip").await.unwrap();
        remove(&instance, "nested").unwrap();
        assert_eq!(on(&instance), ["BSL_v10.1.zip"]);
        remove(&instance, "BSL_v10.1.zip").unwrap();
        assert!(on(&instance).is_empty() && !chosen(&instance).unwrap().0);
        assert!(packs.join("BSL_v10.1.zip.txt").exists() && !packs.join("nested").exists());
        mods::remove(&instance, "two.jar").unwrap();
        assert_eq!(list(&instance).unwrap().loader, "missing");
        assert_eq!(turn_on(&instance, NOWHERE, "26.4", ASTRA).await.unwrap_err().code, "network");
        assert!(!chosen(&instance).unwrap().0);
    }

    #[tokio::test]
    async fn stays_in_its_folder() {
        let folder = Folder::new();
        let instance = setup(&folder);
        let outside = instance.root.join("mine/shaders");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(instance.shaders().join("notes")).unwrap();
        fs::create_dir_all(instance.shaders().join("nested/shaders")).unwrap();
        let absolute = outside.to_string_lossy().into_owned();
        for bad in ["", ".", "..", "../mine", "nested/", "nested/shaders", "./nested", "notes", &absolute] {
            assert_eq!(remove(&instance, bad).unwrap_err().code, "disk", "{bad}");
            assert_eq!(turn_on(&instance, NOWHERE, "26.4", bad).await.unwrap_err().code, "disk", "{bad}");
        }
        assert!(outside.exists() && instance.shaders().join("notes").exists() && instance.shaders().join("nested/shaders").exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(instance.root.join("mine"), instance.shaders().join("link")).unwrap();
            remove(&instance, "link").unwrap();
            assert!(outside.exists() && !instance.shaders().join("link").exists());
        }
    }

    #[test]
    fn adds_mods_and_packs_together() {
        let folder = Folder::new();
        let instance = setup(&folder);
        let make = |name: &str, data: Vec<u8>| {
            fs::write(folder.join(name), data).unwrap();
            folder.join(name)
        };
        let (zoom, astra) = (make("zoom.jar", jar("zoom", "1")), make(ASTRA, pack(&["shaders/a"])));
        for bad in [make("world.zip", pack(&["level.dat"])), make("mod.zip", jar("zoom", "1")), make("pack.jar", pack(&["shaders/a"]))] {
            let problem = mods::add(&instance, &[zoom.clone(), astra.clone(), bad.clone()]).unwrap_err();
            assert_eq!((problem.code, problem.detail.as_str()), ("not_a_mod", bad.file_name().unwrap().to_str().unwrap()));
        }
        assert_eq!((mods::list(&instance).unwrap().len(), list(&instance).unwrap().packs.len()), (2, 0));
        assert_eq!(mods::add(&instance, &[zoom, astra.clone()]).unwrap(), Added { mods: 1, shaders: 1 });
        let packs = list(&instance).unwrap().packs;
        assert!(packs.len() == 1 && packs[0].file == ASTRA && !packs[0].enabled);
        fs::write(&astra, pack(&["shaders/b"])).unwrap();
        // Gleicher Name, anderer Inhalt: das alte bleibt, zweimal dasselbe nicht
        for _ in 0..2 {
            assert_eq!(mods::add(&instance, &[astra.clone()]).unwrap(), Added { mods: 0, shaders: 1 });
        }
        let second = ASTRA.replace(".zip", " (2).zip");
        assert_eq!(fs::read(instance.shaders().join(ASTRA)).unwrap(), pack(&["shaders/a"]));
        assert_eq!(fs::read(instance.shaders().join(second)).unwrap(), pack(&["shaders/b"]));
        assert_eq!(fs::read_dir(instance.shaders()).unwrap().count(), 2);
    }

    #[test]
    fn iris_never_runs_alone() {
        let folder = Folder::new();
        let instance = setup(&folder);
        settle(&instance).unwrap();
        assert!(ready(&instance).unwrap() && is_iris(&instance, "one.jar").unwrap() && !is_iris(&instance, "two.jar").unwrap());
        mods::toggle(&instance, "two.jar", false).unwrap();
        settle(&instance).unwrap();
        assert_eq!(loader(&instance).unwrap(), [Some(false), Some(false)]);
        wake(&instance).unwrap();
        assert!(ready(&instance).unwrap());
        mods::remove(&instance, "two.jar").unwrap();
        settle(&instance).unwrap();
        assert_eq!(loader(&instance).unwrap(), [Some(false), None]);
    }
}
