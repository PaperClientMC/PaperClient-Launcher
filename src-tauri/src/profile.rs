use std::{
    fs,
    io::{self, ErrorKind, Write},
    path::Path,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;

use crate::{
    error::{Problem, Result},
    instances::Own,
    settings::ours,
};

pub fn write(file: &Path, own: &Own, game: &Path, version: &str, java: Option<&str>) -> Result<()> {
    let mut root = read(file)?;
    let profiles = profiles(&mut root)?;
    let now = stamp(OffsetDateTime::now_utc());
    let key = own.key();
    let used = newest(profiles, &key, &now);
    let mut entry = match profiles.shift_remove(&key) {
        Some(Value::Object(entry)) => entry,
        _ => Map::from_iter([("created".to_owned(), json!(now))]),
    };
    entry.insert("name".into(), json!(own.name));
    entry.insert("type".into(), json!("custom"));
    entry.insert("icon".into(), json!(format!("data:image/png;base64,{}", STANDARD.encode(own.icon()))));
    entry.insert("lastVersionId".into(), json!(version));
    entry.insert("gameDir".into(), json!(game.to_string_lossy()));
    entry.insert("lastUsed".into(), json!(used));
    if let Some(args) = java {
        entry.insert("javaArgs".into(), json!(args));
    } else if entry.get("javaArgs").and_then(Value::as_str).is_some_and(ours) {
        entry.shift_remove("javaArgs");
    }
    profiles.insert(key, Value::Object(entry));
    save(file, &root)
}

// Name und Symbol gleich ändern, der Rest kommt beim nächsten Start
pub fn rename(file: &Path, own: &Own) -> Result<()> {
    if !exists(file, &own.key()) {
        return Ok(());
    }
    let mut root = read(file)?;
    if let Some(entry) = profiles(&mut root)?.get_mut(&own.key()).and_then(Value::as_object_mut) {
        entry.insert("name".into(), json!(own.name));
        entry.insert("icon".into(), json!(format!("data:image/png;base64,{}", STANDARD.encode(own.icon()))));
    }
    save(file, &root)
}

pub fn remove(file: &Path, key: &str) -> Result<()> {
    if !file.exists() {
        return Ok(());
    }
    let mut root = read(file)?;
    if profiles(&mut root)?.shift_remove(key).is_some() {
        save(file, &root)?;
    }
    Ok(())
}

pub fn exists(file: &Path, key: &str) -> bool {
    read(file).ok().is_some_and(|root| root.get("profiles").is_some_and(|p| p.get(key).is_some()))
}

pub fn replace(file: &Path, data: &[u8]) -> io::Result<()> {
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let temp = file.with_added_extension("tmp");
    let mut out = fs::File::create(&temp)?;
    out.write_all(data)?;
    out.sync_all()?;
    drop(out);
    #[cfg(unix)]
    if let Ok(meta) = fs::metadata(&file) {
        fs::set_permissions(&temp, meta.permissions())?;
    }
    fs::rename(&temp, &file)
}

fn read(file: &Path) -> Result<Map<String, Value>> {
    let data = match fs::read(file) {
        Ok(data) => data,
        Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    if data.is_empty() {
        return Ok(Map::from_iter([("profiles".into(), json!({})), ("settings".into(), json!({})), ("version".into(), json!(3))]));
    }
    match serde_json::from_slice(&data) {
        Ok(Value::Object(root)) => Ok(root),
        Ok(_) => Err(Problem::new("profiles", "unexpected content")),
        Err(error) => Err(Problem::new("profiles", error)),
    }
}

fn profiles(root: &mut Map<String, Value>) -> Result<&mut Map<String, Value>> {
    root.entry("profiles").or_insert_with(|| json!({})).as_object_mut().ok_or_else(|| Problem::new("profiles", "no profile list"))
}

fn save(file: &Path, root: &Map<String, Value>) -> Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let backup = file.with_added_extension("before-paperclient");
    if file.exists() && !backup.exists() {
        replace(&backup, &fs::read(file)?)?;
    }
    let data = serde_json::to_vec_pretty(root).expect("profiles");
    Ok(replace(file, &data)?)
}

// Der Minecraft Launcher wählt das zuletzt benutzte Profil. Steht ein anderes in der Zukunft, liegt unseres knapp dahinter.
fn newest(profiles: &Map<String, Value>, own: &str, now: &str) -> String {
    let last = profiles.iter().filter(|(key, _)| *key != own).filter_map(|(_, p)| p.get("lastUsed")?.as_str()).max().unwrap_or("");
    if last < now {
        return now.to_owned();
    }
    let year = last.get(..4).and_then(|y| y.parse::<u32>().ok()).unwrap_or(9998);
    format!("{:04}{}", (year + 1).min(9999), last.get(4..).unwrap_or("-01-01T00:00:00.000Z"))
}

fn stamp(t: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{settings::Settings, testing::Folder};

    const KEY: &str = "paperclient";

    fn load(file: &Path) -> Value {
        serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
    }

    #[test]
    fn keeps_everything_else() {
        let folder = Folder::new();
        let file = folder.join("launcher_profiles.json");
        let before = r#"{"clientToken":"x","profiles":{"b":{"lastUsed":"2020-01-01T00:00:00.000Z","name":"Mine","custom":1},"a":{"type":"latest-release","lastUsed":"1970-01-02T00:00:00.000Z"}},"settings":{"keepLauncherOpen":true},"version":3}"#;
        fs::write(&file, before).unwrap();
        write(&file, &Own::default(), Path::new("/games/paperclient"), "fabric-loader-0.20.1-26.4", None).unwrap();
        let mut after = load(&file);
        let ours = after["profiles"].as_object_mut().unwrap().remove(KEY).unwrap();
        assert_eq!(after, serde_json::from_str::<Value>(before).unwrap());
        assert_eq!(ours["lastVersionId"], "fabric-loader-0.20.1-26.4");
        assert_eq!(ours["gameDir"], "/games/paperclient");
        assert!(ours["lastUsed"].as_str().unwrap() > "2026-01-01");
        assert!(ours.get("javaArgs").is_none());
        assert_eq!(fs::read_to_string(folder.join("launcher_profiles.json.before-paperclient")).unwrap(), before);
        remove(&file, KEY).unwrap();
        assert_eq!(load(&file), serde_json::from_str::<Value>(before).unwrap());
    }

    #[test]
    fn keeps_what_the_player_changed() {
        let folder = Folder::new();
        let file = folder.join("p.json");
        let memory = Settings { memory: 4096, ..Settings::default() }.java("26.4");
        write(&file, &Own::default(), Path::new("/g"), "v1", memory.as_deref()).unwrap();
        let mut root = load(&file);
        root["profiles"][KEY]["resolution"] = json!({"width": 1280, "height": 720});
        let created = root["profiles"][KEY]["created"].clone();
        fs::write(&file, root.to_string()).unwrap();
        write(&file, &Own::default(), Path::new("/g"), "v2", None).unwrap();
        let ours = &load(&file)["profiles"][KEY];
        assert_eq!(ours["resolution"]["width"], 1280);
        assert_eq!(ours["created"], created);
        assert_eq!(ours["lastVersionId"], "v2");
        assert!(ours.get("javaArgs").is_none());
        let mut root = load(&file);
        root["profiles"][KEY]["javaArgs"] = json!("-Xmx3G -Dmine=1");
        fs::write(&file, root.to_string()).unwrap();
        write(&file, &Own::default(), Path::new("/g"), "v3", None).unwrap();
        assert_eq!(load(&file)["profiles"][KEY]["javaArgs"], "-Xmx3G -Dmine=1");
    }

    #[test]
    fn every_instance_has_its_own_entry() {
        let folder = Folder::new();
        let file = folder.join("p.json");
        fs::write(&file, r#"{"profiles":{"mine":{"name":"Mine"}},"version":3}"#).unwrap();
        let mut own = Own { id: "survival-1".into(), name: "Survival".into(), color: "blue".into(), ..Own::default() };
        rename(&file, &own).unwrap();
        assert!(!exists(&file, &own.key()));
        write(&file, &Own::default(), Path::new("/g"), "v", None).unwrap();
        write(&file, &own, Path::new("/i"), "v", Some("-Xmx2G")).unwrap();
        let all = load(&file)["profiles"].clone();
        assert_eq!((&all[KEY]["gameDir"], &all["paperclient-survival-1"]["gameDir"]), (&json!("/g"), &json!("/i")));
        assert!(all["paperclient-survival-1"]["lastUsed"].as_str() >= all[KEY]["lastUsed"].as_str());
        assert_ne!(all[KEY]["icon"], all["paperclient-survival-1"]["icon"]);
        own.name = "Redstone".into();
        rename(&file, &own).unwrap();
        let entry = &load(&file)["profiles"]["paperclient-survival-1"];
        assert_eq!((&entry["name"], &entry["javaArgs"]), (&json!("Redstone"), &json!("-Xmx2G")));
        remove(&file, &own.key()).unwrap();
        let mut left = load(&file);
        assert!(left["profiles"].as_object_mut().unwrap().remove(KEY).is_some());
        assert_eq!(left, json!({"profiles": {"mine": {"name": "Mine"}}, "version": 3}));
    }

    #[test]
    fn never_touches_a_damaged_file() {
        let folder = Folder::new();
        let file = folder.join("p.json");
        for broken in ["{\"profiles\":{", "[]", "{\"profiles\":[]}"] {
            fs::write(&file, broken).unwrap();
            assert_eq!(write(&file, &Own::default(), Path::new("/g"), "v", None).unwrap_err().code, "profiles");
            assert_eq!(fs::read_to_string(&file).unwrap(), broken);
        }
    }

    #[test]
    fn is_always_the_last_used_one() {
        let folder = Folder::new();
        let file = folder.join("p.json");
        for other in ["2031-05-05T10:00:00.000Z", "9999-12-31T23:59:59.000Z", "2001-01-01T00:00:00.000Z"] {
            fs::write(&file, json!({"profiles": {"other": {"lastUsed": other}}}).to_string()).unwrap();
            write(&file, &Own::default(), Path::new("/g"), "v", None).unwrap();
            let ours = load(&file)["profiles"][KEY]["lastUsed"].as_str().unwrap().to_owned();
            assert!(ours.as_str() >= other, "{ours} {other}");
        }
    }

    #[test]
    fn stamp_is_a_valid_date() {
        let now = OffsetDateTime::now_utc();
        let parsed = OffsetDateTime::parse(&stamp(now), &time::format_description::well_known::Rfc3339).unwrap();
        assert!((now - parsed).whole_milliseconds() < 2);
    }
}
