use std::{
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{
    error::{Problem, Result},
    instance::Instance,
    mods, net,
    profile::replace,
    shaders,
};

const FOLDER: &str = "paperclient-instances";
const ABOUT: &str = "instance.json";
const NEW: &str = ".new-";
const DELETED: &str = ".deleted-";
const LONGEST: usize = 40;
// Gehört zum alten Lauf und soll nicht mit in die Kopie
const SKIP: [&str; 5] = [ABOUT, "logs", "crash-reports", "debug", ".cache"];

const COLORS: [(&str, &[u8]); 8] = [
    ("ink", include_bytes!("../icons/profile.png")),
    ("blue", include_bytes!("../icons/instances/blue.png")),
    ("teal", include_bytes!("../icons/instances/teal.png")),
    ("green", include_bytes!("../icons/instances/green.png")),
    ("amber", include_bytes!("../icons/instances/amber.png")),
    ("red", include_bytes!("../icons/instances/red.png")),
    ("pink", include_bytes!("../icons/instances/pink.png")),
    ("violet", include_bytes!("../icons/instances/violet.png")),
];

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Own {
    // Leer heißt: die mitgelieferte Instanz in .minecraft/paperclient
    pub id: String,
    pub name: String,
    pub color: String,
    // Leer heißt: immer das neueste, das PaperClient kann
    pub minecraft: String,
    #[serde(default)]
    pub memory: u32,
    #[serde(default)]
    pub created: i64,
}

impl Default for Own {
    fn default() -> Self {
        Self { id: String::new(), name: "PaperClient".into(), color: "ink".into(), minecraft: String::new(), memory: 0, created: 0 }
    }
}

#[derive(Clone, Deserialize)]
pub struct Wish {
    pub name: String,
    pub color: String,
    pub minecraft: String,
    pub memory: u32,
}

#[derive(Debug, Serialize)]
pub struct Contents {
    pub worlds: Vec<String>,
    pub mods: usize,
    pub shaders: usize,
    pub screenshots: usize,
    pub bytes: u64,
}

impl Own {
    pub fn key(&self) -> String {
        if self.id.is_empty() { "paperclient".into() } else { format!("paperclient-{}", self.id) }
    }

    pub fn icon(&self) -> &'static [u8] {
        COLORS.iter().find(|(name, _)| *name == self.color).unwrap_or(&COLORS[0]).1
    }

    pub fn folder(&self, data: &Path) -> PathBuf {
        if self.id.is_empty() { data.join("paperclient") } else { data.join(FOLDER).join(&self.id) }
    }

    fn save(&self, folder: &Path) -> Result<()> {
        Ok(replace(&folder.join(ABOUT), &serde_json::to_vec_pretty(self).expect("instance"))?)
    }

    fn fill(&mut self, data: &Path, wish: Wish) -> Result<()> {
        if !COLORS.iter().any(|(name, _)| *name == wish.color) {
            return Err(Problem::new("disk", "unknown color"));
        }
        self.name = named(data, &wish.name, &self.id)?;
        (self.color, self.minecraft) = (wish.color, wish.minecraft);
        self.memory = if wish.memory >= 1024 { wish.memory } else { 0 };
        Ok(())
    }
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && !id.starts_with('-') && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

// Nur echte Ordner mit unserer Datei darin, keine Verknüpfungen
fn open(folder: &Path) -> Option<Own> {
    let id = folder.file_name()?.to_str().filter(|id| valid(id))?;
    fs::symlink_metadata(folder).ok().filter(|meta| meta.is_dir())?;
    let own: Own = serde_json::from_slice(&fs::read(folder.join(ABOUT)).ok()?).ok()?;
    (own.id == id).then_some(own)
}

pub fn list(data: &Path) -> Vec<Own> {
    let found = fs::read_dir(data.join(FOLDER)).into_iter().flatten().flatten();
    let mut all: Vec<Own> = found.filter_map(|entry| open(&entry.path())).collect();
    all.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
    all.insert(0, Own::default());
    all
}

pub fn find(data: &Path, id: &str) -> Option<Own> {
    if id.is_empty() {
        return Some(Own::default());
    }
    if valid(id) { open(&data.join(FOLDER).join(id)) } else { None }
}

fn known(data: &Path, id: &str) -> Result<Own> {
    find(data, id).ok_or_else(|| Problem::new("no_instance", id))
}

fn own(data: &Path, id: &str) -> Result<Own> {
    known(data, id).and_then(|own| if own.id.is_empty() { Err(Problem::new("no_instance", "")) } else { Ok(own) })
}

fn named(data: &Path, name: &str, id: &str) -> Result<String> {
    let name = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > LONGEST {
        return Err(Problem::new("name_empty", ""));
    }
    let same = |other: &Own| other.id != id && other.name.to_lowercase() == name.to_lowercase();
    if list(data).iter().any(same) { Err(Problem::new("name_taken", name)) } else { Ok(name) }
}

fn fresh_id(name: &str, now: OffsetDateTime) -> String {
    let words = name.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-");
    let short: String = words.chars().take(24).collect();
    let end = &net::sha1(format!("{name}{}{}", now.unix_timestamp_nanos(), std::process::id()).as_bytes())[..6];
    format!("{}-{end}", if short.is_empty() { "instance" } else { short.trim_end_matches('-') })
}

pub fn create(data: &Path, wish: Wish) -> Result<Own> {
    build(data, wish, |_| Ok(()))
}

pub fn edit(data: &Path, id: &str, wish: Wish) -> Result<Own> {
    let mut own = own(data, id)?;
    own.fill(data, wish)?;
    own.save(&own.folder(data))?;
    Ok(own)
}

pub fn duplicate(data: &Path, id: &str, minecraft: &str, step: &mut impl FnMut(u64, u64)) -> Result<Own> {
    let from = known(data, id)?;
    let taken = list(data);
    let base: String = from.name.chars().take(LONGEST - 5).collect();
    let name = (2..).map(|n| format!("{} ({n})", base.trim_end())).find(|name| !taken.iter().any(|o| o.name.eq_ignore_ascii_case(name)));
    let wish = Wish {
        name: name.expect("name"),
        color: from.color.clone(),
        minecraft: if from.minecraft.is_empty() { minecraft.into() } else { from.minecraft.clone() },
        memory: from.memory,
    };
    let source = from.folder(data);
    build(data, wish, |target| {
        if !source.is_dir() {
            return Ok(());
        }
        let mut files = Vec::new();
        let target = fs::canonicalize(target)?;
        collect(&source, Path::new(""), &mut Vec::new(), &target, &mut files)?;
        let total = files.iter().map(|(_, size)| size.unwrap_or(0)).sum();
        for (path, size) in files {
            match size {
                None => fs::create_dir_all(target.join(path))?,
                Some(size) => {
                    fs::copy(source.join(&path), target.join(path))?;
                    step(size, total);
                }
            }
        }
        Ok(())
    })
}

// Der Ordner bekommt seinen richtigen Namen erst, wenn alles darin ist
fn build(data: &Path, wish: Wish, fill: impl FnOnce(&Path) -> Result<()>) -> Result<Own> {
    let root = data.join(FOLDER);
    fs::create_dir_all(&root)?;
    sweep(&root);
    let now = OffsetDateTime::now_utc();
    let mut own = Own { created: (now.unix_timestamp_nanos() / 1_000_000) as i64, ..Own::default() };
    own.id = fresh_id(&wish.name, now);
    own.fill(data, wish)?;
    let (temp, target) = (root.join(format!("{NEW}{}", own.id)), root.join(&own.id));
    let result = (|| {
        fs::create_dir(&temp)?;
        fill(&temp)?;
        own.save(&temp)?;
        if target.exists() {
            return Err(Problem::new("disk", "folder exists"));
        }
        Ok(fs::rename(&temp, &target)?)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&temp);
    }
    result.map(|()| own)
}

// Verknüpfte Ordner werden mitkopiert, aber nie im Kreis oder in die Kopie selbst
fn collect(root: &Path, path: &Path, above: &mut Vec<PathBuf>, target: &Path, files: &mut Vec<(PathBuf, Option<u64>)>) -> io::Result<()> {
    let real = fs::canonicalize(root.join(path))?;
    if above.contains(&real) || !above.is_empty() && target.starts_with(&real) {
        return Ok(());
    }
    above.push(real);
    for entry in fs::read_dir(root.join(path))? {
        let name = entry?.file_name();
        let place = path.join(&name);
        if above.len() == 1 && SKIP.iter().any(|skip| name == *skip) || name == "session.lock" || name.to_string_lossy().ends_with(".part") {
            continue;
        }
        match fs::metadata(root.join(&place)) {
            Ok(meta) if meta.is_dir() => {
                files.push((place.clone(), None));
                collect(root, &place, above, target, files)?;
            }
            Ok(meta) if meta.is_file() => files.push((place, Some(meta.len()))),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    above.pop();
    Ok(())
}

// Erst beiseite, dann das Profil, dann löschen. Bis dahin lässt sich alles zurücknehmen
pub fn delete(data: &Path, id: &str, profiles: impl FnOnce(&Own) -> Result<()>) -> Result<()> {
    let own = own(data, id)?;
    let (root, folder) = (data.join(FOLDER), own.folder(data));
    if fs::canonicalize(&folder)?.parent() != Some(&fs::canonicalize(&root)?) {
        return Err(Problem::new("no_instance", id));
    }
    sweep(&root);
    let away = root.join(format!("{DELETED}{id}"));
    fs::rename(&folder, &away)?;
    if let Err(problem) = profiles(&own) {
        fs::rename(&away, &folder)?;
        return Err(problem);
    }
    // Was gerade gesperrt ist, kommt beim nächsten Mal weg
    let _ = fs::remove_dir_all(&away);
    let _ = fs::remove_dir(&root);
    Ok(())
}

fn sweep(root: &Path) {
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = [NEW, DELETED].iter().any(|start| name.strip_prefix(start).is_some_and(valid));
        if ours && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

pub fn contents(data: &Path, id: &str) -> Result<Contents> {
    let folder = known(data, id)?.folder(data);
    let instance = Instance { root: folder.clone() };
    let mut worlds: Vec<String> =
        mods::entries(&folder.join("saves"))?.into_iter().filter(|(path, _)| path.join("level.dat").is_file()).map(|(_, name)| name).collect();
    worlds.sort_by_key(|name| name.to_lowercase());
    Ok(Contents {
        worlds,
        mods: mods::list(&instance)?.iter().filter(|m| !m.fixed).count(),
        shaders: shaders::list(&instance)?.packs.len(),
        screenshots: mods::entries(&folder.join("screenshots"))?.iter().filter(|(_, name)| name.ends_with(".png")).count(),
        bytes: weight(&folder),
    })
}

fn weight(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => weight(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

// Für alte Einstellungen, deren Instanz es nicht mehr gibt
pub fn chosen(data: &Path, id: &str) -> Own {
    find(data, id).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    fn wish(name: &str) -> Wish {
        Wish { name: name.into(), color: "blue".into(), minecraft: "26.4".into(), memory: 0 }
    }

    fn names(data: &Path) -> Vec<String> {
        list(data).into_iter().map(|own| own.name).collect()
    }

    fn count(data: &Path) -> usize {
        fs::read_dir(data.join(FOLDER)).map_or(0, Iterator::count)
    }

    #[test]
    fn creates_edits_and_deletes() {
        let data = Folder::new();
        fs::create_dir_all(data.join("paperclient/saves/Mine")).unwrap();
        assert_eq!(names(&data), ["PaperClient"]);
        let one = create(&data, wish("  Über \n Survival ")).unwrap();
        assert_eq!((one.name.as_str(), one.folder(&data).is_dir()), ("Über Survival", true));
        assert!(valid(&one.id) && one.id.contains("survival"), "{}", one.id);
        assert_eq!(create(&data, wish("über survival")).unwrap_err().code, "name_taken");
        assert_eq!(create(&data, wish("paperclient")).unwrap_err().code, "name_taken");
        assert_eq!(create(&data, wish("  ")).unwrap_err().code, "name_empty");
        assert_eq!(create(&data, wish(&"x".repeat(41))).unwrap_err().code, "name_empty");
        assert_eq!(create(&data, Wish { color: "../x".into(), ..wish("Bad") }).unwrap_err().code, "disk");
        assert_eq!(count(&data), 1);

        let next = edit(&data, &one.id, Wish { memory: 4096, ..wish("Redstone") }).unwrap();
        assert_eq!((next.id.as_str(), next.memory, next.created), (one.id.as_str(), 4096, one.created));
        assert_eq!(edit(&data, &one.id, wish("REDSTONE")).unwrap().name, "REDSTONE");
        assert_eq!(edit(&data, "", wish("Other")).unwrap_err().code, "no_instance");
        assert_eq!(names(&data), ["PaperClient", "REDSTONE"]);

        // Klappt das Profil nicht, bleibt alles da
        assert_eq!(delete(&data, &one.id, |_| Err(Problem::new("profiles", ""))).unwrap_err().code, "profiles");
        assert_eq!(names(&data).len(), 2);
        delete(&data, &one.id, |_| Ok(())).unwrap();
        assert_eq!(names(&data), ["PaperClient"]);
        assert!(!data.join(FOLDER).exists() && data.join("paperclient/saves/Mine").is_dir());
    }

    #[test]
    fn only_deletes_its_own_folders() {
        let data = Folder::new();
        let root = data.join(FOLDER);
        for name in ["foreign", "copied", ".deleted-old-1", ".hidden"] {
            fs::create_dir_all(root.join(name)).unwrap();
            fs::write(root.join(name).join("keep"), "x").unwrap();
        }
        let one = create(&data, wish("One")).unwrap();
        // Von Hand kopiert: die Kennung passt nicht zum Ordner
        fs::copy(one.folder(&data).join(ABOUT), root.join("copied").join(ABOUT)).unwrap();
        for id in ["", "foreign", "copied", "..", ".", "../paperclient", "a/b", ".hidden", "missing"] {
            assert_eq!(delete(&data, id, |_| panic!()).unwrap_err().code, "no_instance", "{id}");
        }
        delete(&data, &one.id, |_| Ok(())).unwrap();
        assert!(["foreign", "copied", ".hidden"].iter().all(|name| root.join(name).join("keep").exists()));
        assert!(!root.join(".deleted-old-1").exists());
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_links_when_deleting() {
        use std::os::unix::fs::symlink;
        let data = Folder::new();
        let precious = data.join("precious");
        fs::create_dir_all(&precious).unwrap();
        fs::write(precious.join("world"), "x").unwrap();
        let one = create(&data, wish("One")).unwrap();
        symlink(&precious, one.folder(&data).join("saves")).unwrap();
        // Ein Kreis und ein Weg in die Kopie selbst
        symlink(one.folder(&data), one.folder(&data).join("loop")).unwrap();
        symlink(&*data, one.folder(&data).join("all")).unwrap();
        let two = duplicate(&data, &one.id, "26.4", &mut |_, _| {}).unwrap();
        assert_eq!(fs::read_to_string(two.folder(&data).join("saves/world")).unwrap(), "x");
        assert!(!two.folder(&data).join("saves").is_symlink());
        delete(&data, &one.id, |_| Ok(())).unwrap();
        delete(&data, &two.id, |_| Ok(())).unwrap();
        assert!(precious.join("world").exists());
    }

    #[test]
    fn duplicates_everything_but_logs() {
        let data = Folder::new();
        let base = data.join("paperclient");
        for (file, text) in [("saves/A/level.dat", "level"), ("saves/A/session.lock", "x"), ("logs/latest.log", "x"), ("config/logs/a", "y"), ("launcher.json", "{}")] {
            fs::create_dir_all(base.join(file).parent().unwrap()).unwrap();
            fs::write(base.join(file), text).unwrap();
        }
        let mut seen = (0, 0);
        let two = duplicate(&data, "", "26.4", &mut |more, total| seen = (seen.0 + more, total)).unwrap();
        assert_eq!((two.name.as_str(), two.minecraft.as_str(), seen), ("PaperClient (2)", "26.4", (8, 8)));
        let folder = two.folder(&data);
        assert_eq!(fs::read_to_string(folder.join("saves/A/level.dat")).unwrap(), "level");
        assert!(folder.join("config/logs/a").exists() && !folder.join("logs").exists() && !folder.join("saves/A/session.lock").exists());
        assert_eq!(duplicate(&data, &two.id, "26.4", &mut |_, _| {}).unwrap().name, "PaperClient (2) (2)");
        let all = contents(&data, &two.id).unwrap();
        assert_eq!((all.worlds, all.mods, all.shaders, all.screenshots), (vec!["A".to_owned()], 0, 0, 0));
        assert!(all.bytes > 8 && base.join("logs/latest.log").exists());
    }

    #[test]
    fn falls_back_to_the_default() {
        let data = Folder::new();
        assert_eq!(chosen(&data, "gone-1"), Own::default());
        assert_eq!(Own::default().folder(&data), data.join("paperclient"));
        assert_eq!(Own::default().key(), "paperclient");
    }
}
