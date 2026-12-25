use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use zip::ZipArchive;

use crate::{
    error::Result,
    instance::Instance,
    mods::{self, Mod},
};

const LIMIT: u64 = 4 << 20;
const FRESH: Duration = Duration::from_secs(3 * 24 * 3600);
// Minecraft und Java selbst sind nie die gesuchte Mod
const OURS: [&str; 12] = [
    "java.", "javax.", "jdk.", "sun.", "com.sun.", "net.minecraft.", "com.mojang.", "net.fabricmc.", "org.spongepowered.", "org.lwjgl.", "it.unimi.", "com.google.",
];
const DRIVERS: [&str; 12] =
    ["nvoglv", "nvidia", "atio", "amdvlk", "amdxx", "ig4", "ig7", "ig8", "ig9", "igxe", "libgallium", "libvulkan"];

#[derive(Debug, PartialEq, Serialize)]
pub struct Crash {
    pub kind: &'static str,
    pub file: String,
    pub time: u64,
    pub mods: Vec<Suspect>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Suspect {
    pub file: String,
    pub name: String,
}

struct Found {
    path: PathBuf,
    time: SystemTime,
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs())
}

// Der letzte Absturz, wenn danach nicht wieder normal gespielt wurde
pub fn last(instance: &Instance) -> Result<Option<Crash>> {
    let log = found(instance.root.join("logs/latest.log"));
    let mut reports: Vec<Found> = Vec::new();
    for (folder, start, end) in [(instance.root.join("crash-reports"), "crash-", ".txt"), (instance.root.clone(), "hs_err_pid", ".log")] {
        reports.extend(mods::entries(&folder)?.into_iter().filter(|(_, name)| name.starts_with(start) && name.ends_with(end)).filter_map(|(path, _)| found(path)));
    }
    let newest = reports.into_iter().max_by_key(|report| report.time);
    let newest = match (newest, log) {
        // Das Spiel lief seitdem nochmal
        (Some(report), Some(log)) if log.time > report.time + Duration::from_secs(120) => Some(log),
        (Some(report), _) => Some(report),
        (None, log) => log,
    };
    let Some(newest) = newest else { return Ok(None) };
    if newest.time.elapsed().is_ok_and(|age| age > FRESH) || seconds(newest.time) <= seen(instance) {
        return Ok(None);
    }
    let text = read(&newest.path)?;
    let is_log = newest.path.ends_with("latest.log");
    if is_log && !unfit(&text) {
        return Ok(None);
    }
    let all = mods::list(instance)?;
    let (kind, names) = judge(&text, &all, instance);
    let mods = names.into_iter().filter_map(|id| all.iter().find(|m| m.id == id && m.enabled && !m.fixed)).take(3);
    let mods: Vec<_> = mods.map(|m| Suspect { file: m.file.clone(), name: m.name.clone() }).collect();
    let kind = if kind == "mod" && mods.is_empty() { "unknown" } else { kind };
    let file = newest.path.strip_prefix(&instance.root).unwrap_or(&newest.path).to_string_lossy().into_owned();
    Ok(Some(Crash { kind, file, time: seconds(newest.time), mods }))
}

pub fn dismiss(instance: &Instance, time: u64) -> Result<()> {
    Ok(fs::write(instance.root.join(".paperclient-crash"), time.to_string())?)
}

fn seen(instance: &Instance) -> u64 {
    fs::read_to_string(instance.root.join(".paperclient-crash")).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0)
}

fn found(path: PathBuf) -> Option<Found> {
    let time = path.metadata().ok()?.modified().ok()?;
    Some(Found { path, time })
}

fn read(path: &Path) -> Result<String> {
    let mut data = Vec::new();
    fs::File::open(path)?.take(LIMIT).read_to_end(&mut data)?;
    Ok(String::from_utf8_lossy(&data).into_owned())
}

// Fabric bricht vor dem Start ab, dann gibt es keinen Absturzbericht
fn unfit(log: &str) -> bool {
    log.contains("Incompatible mods found!") || log.contains("Some of your mods are incompatible")
}

fn judge(text: &str, all: &[Mod], instance: &Instance) -> (&'static str, Vec<String>) {
    if text.contains("java.lang.OutOfMemoryError") || text.contains("insufficient memory for the Java Runtime") {
        return ("memory", Vec::new());
    }
    if unfit(text) {
        return ("unfit", after(text, "Mod '").filter_map(|rest| Some(rest.split_once("' (")?.1.split_once(')')?.0.to_owned())).fold(Vec::new(), once));
    }
    if text.contains("A fatal error has been detected by the Java Runtime") {
        let frame = text.split_once("# Problematic frame:").and_then(|(_, rest)| rest.lines().nth(1)).unwrap_or("").to_lowercase();
        return (if DRIVERS.iter().any(|name| frame.contains(name)) { "graphics" } else { "unknown" }, Vec::new());
    }
    // Was nach der Beschreibung kommt, listet nur noch alle Mods auf
    let trace = text.split_once("A detailed walkthrough").map_or(text, |(start, _)| start);
    let mut ids: Vec<String> = Vec::new();
    for start in ["provided by '", "from mod "] {
        ids.extend(after(trace, start).map(|rest| rest.chars().take_while(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).collect::<String>()));
    }
    // Die innerste Ursache steht zuletzt
    let mut classes = Vec::new();
    for part in trace.split("Caused by: ").collect::<Vec<_>>().into_iter().rev() {
        for line in part.lines().filter_map(|line| line.trim_start().strip_prefix("at ")) {
            let call = line.split('(').next().unwrap_or(line).rsplit('/').next().unwrap_or(line);
            // Eingebaute Mixins tragen die Mod im Namen: handler$abc000$modid$name
            let mut pieces = call.rsplit('.').next().unwrap_or("").split('$');
            if let (Some(_), Some(code), Some(id), Some(_)) = (pieces.next(), pieces.next(), pieces.next(), pieces.next())
                && code.len() == 6
            {
                classes.push(Err(id.to_owned()));
            } else if let Some((class, _)) = call.rsplit_once('.')
                && !OURS.iter().any(|start| class.starts_with(start))
            {
                classes.push(Ok(class.split('$').next().unwrap_or(class).replace('.', "/") + ".class"));
            }
        }
    }
    let wanted: Vec<_> = classes.iter().filter_map(|c| c.as_ref().ok().cloned()).fold(Vec::new(), once).into_iter().take(40).collect();
    let mut owners = std::collections::HashMap::new();
    if !wanted.is_empty() {
        for own in all.iter().filter(|m| m.enabled) {
            let Some(mut zip) = mods::open(&instance.mods().join(&own.file)) else { continue };
            for class in holds(&mut zip, &wanted) {
                owners.entry(class).or_insert_with(|| own.id.clone());
            }
        }
    }
    ids.extend(classes.into_iter().filter_map(|class| match class {
        Ok(class) => owners.get(&class).cloned(),
        // Mixins schreiben Bindestriche als Unterstriche
        Err(id) => Some(all.iter().find(|m| m.id.replace('-', "_") == id.replace('-', "_")).map_or(id, |m| m.id.clone())),
    }));
    let ids = ids.into_iter().fold(Vec::new(), once);
    // Fabric API und wir selbst nur, wenn sonst niemand infrage kommt
    let others: Vec<_> = ids.iter().filter(|id| all.iter().any(|m| m.id == **id && !m.fixed)).cloned().collect();
    if others.is_empty() && ids.iter().any(|id| id == "paperclient") {
        return ("own", Vec::new());
    }
    ("mod", others)
}

fn after<'a>(text: &'a str, start: &'a str) -> impl Iterator<Item = &'a str> {
    text.match_indices(start).map(move |(at, _)| &text[at + start.len()..])
}

fn once(mut all: Vec<String>, next: String) -> Vec<String> {
    if !all.contains(&next) {
        all.push(next);
    }
    all
}

// Auch Bibliotheken, die eine Mod mitbringt
fn holds<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>, wanted: &[String]) -> Vec<String> {
    let mut found: Vec<String> = wanted.iter().filter(|class| zip.index_for_name(class).is_some()).cloned().collect();
    let inner: Vec<String> = zip.file_names().flatten().map(|name| name.into_owned()).filter(|name| name.starts_with("META-INF/jars/") && name.ends_with(".jar")).collect();
    for name in inner {
        let mut data = Vec::new();
        let whole = zip.by_name(&name).is_ok_and(|file| file.take(LIMIT * 4).read_to_end(&mut data).is_ok());
        if whole && let Ok(jar) = ZipArchive::new(Cursor::new(data)) {
            found.extend(wanted.iter().filter(|class| jar.index_for_name(class).is_some()).cloned());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;
    use crate::{instance::State, testing::Folder};

    fn jar(id: &str, class: &str, inner: Option<Vec<u8>>) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("fabric.mod.json", SimpleFileOptions::default()).unwrap();
        write!(zip, "{{\"id\":\"{id}\",\"name\":\"The {id}\",\"version\":\"1\"}}").unwrap();
        zip.start_file(class, SimpleFileOptions::default()).unwrap();
        if let Some(inner) = inner {
            zip.start_file("META-INF/jars/lib.jar", SimpleFileOptions::default()).unwrap();
            zip.write_all(&inner).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn setup(folder: &Folder) -> Instance {
        let instance = Instance { root: folder.join("paperclient") };
        fs::create_dir_all(instance.mods()).unwrap();
        fs::create_dir_all(instance.root.join("crash-reports")).unwrap();
        for (file, data) in [
            ("paperclient.jar", jar("paperclient", "dev/paperstream/A.class", None)),
            ("zoom.jar", jar("zoom", "a/zoom/Zoom.class", Some(jar("lib", "b/lib/Lib.class", None)))),
            ("big-map.jar", jar("big-map", "c/map/Map.class", None)),
        ] {
            fs::write(instance.mods().join(file), data).unwrap();
        }
        instance.keep(&State { files: [("paperclient".into(), "paperclient.jar".into())].into(), ..State::default() }).unwrap();
        instance
    }

    fn report(instance: &Instance, text: &str) -> Option<(&'static str, Vec<String>)> {
        fs::write(instance.root.join("crash-reports/crash-1-client.txt"), text).unwrap();
        last(instance).unwrap().map(|crash| (crash.kind, crash.mods.into_iter().map(|m| m.file).collect()))
    }

    #[test]
    fn finds_the_mod() {
        let folder = Folder::new();
        let instance = setup(&folder);
        let one = |kind, file: &str| Some((kind, vec![file.to_owned()]));
        assert_eq!(report(&instance, "x\n\tat knot//net.minecraft.A.b(A.java:1)\n\tat knot//a.zoom.Zoom$1.run(Zoom.java:3)\n"), one("mod", "zoom.jar"));
        assert_eq!(report(&instance, "x\n\tat b.lib.Lib.run(Lib.java:3)\n"), one("mod", "zoom.jar"));
        assert_eq!(report(&instance, "x\n\tat net.minecraft.A.handler$abc000$big_map$draw(A.java:3)\n"), one("mod", "big-map.jar"));
        assert_eq!(report(&instance, "Could not execute entrypoint, provided by 'big-map' at 'c.X'!"), one("mod", "big-map.jar"));
        let both = "x\n\tat a.zoom.Zoom.run(Z.java:3)\nCaused by: y\n\tat c.map.Map.run(M.java:3)\n";
        assert_eq!(report(&instance, both), Some(("mod", vec!["big-map.jar".to_owned(), "zoom.jar".to_owned()])));
    }

    #[test]
    fn knows_other_reasons() {
        let folder = Folder::new();
        let instance = setup(&folder);
        assert_eq!(report(&instance, "x\n\tat dev.paperstream.A.b(A.java:1)\n"), Some(("own", vec![])));
        assert_eq!(report(&instance, "x\n\tat net.minecraft.A.b(A.java:1)\n"), Some(("unknown", vec![])));
        assert_eq!(report(&instance, "java.lang.OutOfMemoryError: Java heap space"), Some(("memory", vec![])));
        let fatal = "# A fatal error has been detected by the Java Runtime Environment:\n# Problematic frame:\n# C  [nvoglv64.dll+0x1]\n";
        assert_eq!(report(&instance, fatal), Some(("graphics", vec![])));
    }

    #[test]
    fn stays_quiet_when_it_is_over() {
        let folder = Folder::new();
        let instance = setup(&folder);
        assert_eq!(last(&instance).unwrap(), None);
        fs::create_dir_all(instance.root.join("logs")).unwrap();
        let log = instance.root.join("logs/latest.log");
        fs::write(&log, "all good").unwrap();
        assert_eq!(last(&instance).unwrap(), None);
        fs::write(&log, "Incompatible mods found!\n - Mod 'The zoom' (zoom) 1 requires version 2 of mod 'X' (x)").unwrap();
        let crash = last(&instance).unwrap().unwrap();
        assert_eq!((crash.kind, crash.mods[0].file.as_str()), ("unfit", "zoom.jar"));
        dismiss(&instance, crash.time).unwrap();
        assert_eq!(last(&instance).unwrap(), None);
    }
}
