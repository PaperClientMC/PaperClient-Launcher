use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    error::{Problem, Result},
    instance::gone,
    manifest::{Build, Launcher},
    net, official,
    profile::replace,
};

pub const PROBE: &str = "--probe";
const MARK: &str = "update.json";
const STARTS: u32 = 3;
const PATIENCE: Duration = Duration::from_secs(40);

// Bis die neue Version einmal richtig da war, bleibt die alte daneben liegen
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Mark {
    version: String,
    starts: u32,
    failed: bool,
    told: bool,
}

#[derive(Debug, PartialEq)]
pub enum Begin {
    Normal,
    Back,
}

#[derive(Clone, Debug)]
pub struct Place {
    pub program: PathBuf,
    pub platform: &'static str,
}

impl Place {
    // Muss gleich beim Start gefragt werden, nach dem Tausch zeigt Linux auf die alte Datei
    pub fn here() -> Option<Self> {
        let image = std::env::var_os("APPIMAGE").filter(|_| cfg!(target_os = "linux") && std::env::var_os("APPDIR").is_some());
        let platform = match (std::env::consts::OS, std::env::consts::ARCH, &image) {
            ("windows", "x86_64", _) => "windows-x86_64",
            ("linux", "x86_64", None) => "linux-x86_64",
            ("linux", "x86_64", Some(_)) => "linux-x86_64-appimage",
            _ => return None,
        };
        let program = image.map(PathBuf::from).or_else(|| std::env::current_exe().ok())?;
        // canonicalize gäbe unter Windows \\?\-Pfade
        let program = if cfg!(windows) { program } else { fs::canonicalize(program).ok()? };
        Some(Self { program, platform })
    }

    pub fn build<'a>(&self, launcher: &'a Launcher) -> Option<&'a Build> {
        launcher.builds.get(self.platform).filter(|build| build.trusted())
    }

    // Die Endung bleibt, sonst startet Windows die Datei nicht
    fn beside(&self, word: &str) -> PathBuf {
        let stem = self.program.file_stem().unwrap_or_default().to_string_lossy();
        let end = self.program.extension().map_or(String::new(), |end| format!(".{}", end.to_string_lossy()));
        self.program.with_file_name(format!("{stem}.{word}{end}"))
    }

    fn old(&self) -> PathBuf {
        self.beside("old")
    }

    pub async fn fetch(&self, build: &Build, version: &str, step: &mut impl FnMut(u64)) -> Result<()> {
        if !build.trusted() {
            return Err(Problem::new("signature", "unexpected address"));
        }
        let new = self.beside("new");
        // Zeigt vor dem Laden, ob hier überhaupt geschrieben werden darf
        fs::write(&new, b"").map_err(stuck)?;
        let result = async {
            net::download(&build.url, &build.sha512, build.size, &new, step).await.map_err(stuck)?;
            #[cfg(unix)]
            fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(stuck)?;
            let (new, version) = (new.clone(), version.to_owned());
            tauri::async_runtime::spawn_blocking(move || probe(&new, &version)).await.map_err(|error| Problem::new("update_broken", error))?
        };
        let result = result.await;
        if result.is_err() {
            let _ = fs::remove_file(&new);
        }
        result
    }

    // Eine laufende .exe lässt sich nicht überschreiben, aber umbenennen
    pub fn swap(&self, config: &Path, version: &str) -> Result<()> {
        let (new, old) = (self.beside("new"), self.old());
        Mark { version: version.into(), ..Mark::default() }.save(config)?;
        let result = (|| {
            gone(fs::remove_file(&old))?;
            if cfg!(windows) {
                fs::rename(&self.program, &old)?;
            } else {
                // So gibt es keinen Moment ohne Launcher
                fs::copy(&self.program, &old)?;
            }
            fs::rename(&new, &self.program).inspect_err(|_| {
                if cfg!(windows) {
                    let _ = fs::rename(&old, &self.program);
                }
            })
        })();
        if result.is_err() {
            let _ = fs::remove_file(&new);
            let _ = fs::remove_file(config.join(MARK));
            // Unter Windows ist die alte Datei hier schon wieder an ihrem Platz
            if self.program.exists() {
                let _ = fs::remove_file(&old);
            }
        }
        result.map_err(stuck)
    }

    pub fn swap_back(&self) -> std::io::Result<()> {
        let old = self.old();
        if !old.is_file() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        if !cfg!(windows) {
            return fs::rename(&old, &self.program);
        }
        let bad = self.beside("new");
        gone(fs::remove_file(&bad))?;
        fs::rename(&self.program, &bad)?;
        fs::rename(&old, &self.program).inspect_err(|_| {
            let _ = fs::rename(&bad, &self.program);
        })
    }

    pub fn start(&self) -> std::io::Result<()> {
        official::spawn(Command::new(&self.program))
    }

    pub fn begin(&self, config: &Path, now: &str) -> Begin {
        let Some(mut mark) = Mark::load(config) else {
            self.clean();
            return Begin::Normal;
        };
        if mark.failed {
            self.clean();
            return Begin::Normal;
        }
        if mark.version != now {
            let _ = fs::remove_file(config.join(MARK));
            self.clean();
            return Begin::Normal;
        }
        if mark.starts >= STARTS && self.swap_back().is_ok() {
            mark.failed = true;
            let _ = mark.save(config);
            return Begin::Back;
        }
        mark.starts += 1;
        let _ = mark.save(config);
        Begin::Normal
    }

    // Der alte Launcher braucht unter Windows einen Moment, bis er seine Datei freigibt
    fn clean(&self) {
        let leftovers = [self.old(), self.beside("new"), self.beside("new").with_added_extension("part")];
        if leftovers.iter().all(|file| gone(fs::remove_file(file)).is_ok()) {
            return;
        }
        std::thread::spawn(move || {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(500));
                if leftovers.iter().all(|file| gone(fs::remove_file(file)).is_ok()) {
                    return;
                }
            }
        });
    }

    // Die Oberfläche ist da, die alte Version wird nicht mehr gebraucht
    pub fn confirm(&self, config: &Path, now: &str) -> Option<&'static str> {
        let mut mark = Mark::load(config)?;
        if mark.failed {
            let first = !mark.told;
            mark.told = true;
            let _ = mark.save(config);
            return first.then_some("back");
        }
        if mark.version != now {
            return None;
        }
        let _ = fs::remove_file(config.join(MARK));
        self.clean();
        Some("updated")
    }
}

impl Mark {
    fn load(config: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(config.join(MARK)).ok()?).ok()
    }

    fn save(&self, config: &Path) -> Result<()> {
        fs::create_dir_all(config)?;
        Ok(replace(&config.join(MARK), &serde_json::to_vec(self).expect("mark"))?)
    }
}

// Was hier schon einmal nicht lief, kommt nicht von selbst wieder
pub fn refused(config: &Path, version: &str) -> bool {
    Mark::load(config).is_some_and(|mark| mark.failed && mark.version == version)
}

pub fn unmark(config: &Path) {
    let _ = fs::remove_file(config.join(MARK));
}

fn stuck(problem: impl Into<Problem>) -> Problem {
    let problem = problem.into();
    if ["denied", "disk"].contains(&problem.code) { Problem::new("update_place", problem.detail) } else { problem }
}

// Startet die neue Version kurz ohne Fenster: läuft sie hier und ist sie die angekündigte?
fn probe(program: &Path, version: &str) -> Result<()> {
    let broken = |detail: String| Problem::new("update_broken", detail);
    let mut command = Command::new(program);
    command.arg(PROBE).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let begin = Instant::now();
    let mut child = loop {
        match command.spawn() {
            // Ein gleichzeitig gestartetes Programm kann die Datei noch kurz offen halten
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy && begin.elapsed().as_secs() < 3 => {
                std::thread::sleep(Duration::from_millis(100));
            }
            other => break other.map_err(|error| broken(error.to_string()))?,
        }
    };
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if begin.elapsed() > PATIENCE {
            let _ = child.kill();
            let _ = child.wait();
            return Err(broken("no answer".into()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut text = String::new();
    if let Some(out) = child.stdout.take() {
        let _ = out.take(200).read_to_string(&mut text);
    }
    if text.trim() == version { Ok(()) } else { Err(broken(format!("says {text:?}"))) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    fn place(folder: &Path) -> Place {
        let program = folder.join(if cfg!(windows) { "launcher.exe" } else { "launcher" });
        fs::write(&program, "one").unwrap();
        Place { program, platform: "linux-x86_64" }
    }

    fn text(file: &Path) -> String {
        fs::read_to_string(file).unwrap_or_default()
    }

    #[test]
    fn swaps_confirms_and_cleans_up() {
        let (folder, config) = (Folder::new(), Folder::new());
        let place = place(&folder);
        fs::write(place.beside("new"), "two").unwrap();
        place.swap(&config, "2").unwrap();
        assert_eq!((text(&place.program), text(&place.old())), ("two".into(), "one".into()));
        assert_eq!(place.begin(&config, "2"), Begin::Normal);
        assert!(place.old().exists());
        assert_eq!(place.confirm(&config, "2"), Some("updated"));
        assert_eq!(place.confirm(&config, "2"), None);
        assert_eq!(fs::read_dir(&*folder).unwrap().count(), 1);
        assert_eq!(fs::read_dir(&*config).unwrap().count(), 0);
    }

    #[test]
    fn goes_back_when_the_new_one_never_shows_up() {
        let (folder, config) = (Folder::new(), Folder::new());
        let place = place(&folder);
        fs::write(place.beside("new"), "two").unwrap();
        place.swap(&config, "2").unwrap();
        for _ in 0..STARTS {
            assert_eq!(place.begin(&config, "2"), Begin::Normal);
        }
        assert_eq!(place.begin(&config, "2"), Begin::Back);
        assert_eq!(text(&place.program), "one");
        assert_eq!(place.begin(&config, "1"), Begin::Normal);
        assert_eq!(place.confirm(&config, "1"), Some("back"));
        assert_eq!(place.confirm(&config, "1"), None);
        assert!(refused(&config, "2") && !refused(&config, "3"));
        assert_eq!(fs::read_dir(&*folder).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_swap_changes_nothing() {
        let (folder, config) = (Folder::new(), Folder::new());
        let place = place(&folder);
        assert_eq!(place.swap(&config, "2").unwrap_err().code, "update_place");
        assert_eq!(text(&place.program), "one");
        assert!(!place.old().exists() && !config.join(MARK).exists());
        // Abgebrochen, bevor getauscht wurde
        Mark { version: "2".into(), ..Mark::default() }.save(&config).unwrap();
        fs::write(place.beside("new"), "half").unwrap();
        assert_eq!(place.begin(&config, "1"), Begin::Normal);
        assert!(!place.beside("new").exists() && !config.join(MARK).exists());
    }

    #[tokio::test]
    async fn refuses_foreign_addresses() {
        let folder = Folder::new();
        let place = place(&folder);
        let build = Build { url: "https://example.org/a".into(), sha512: "ab".repeat(64), size: 3 };
        assert_eq!(place.fetch(&build, "2", &mut |_| {}).await.unwrap_err().code, "signature");
        let launcher = Launcher { version: "2".into(), page: String::new(), builds: [("linux-x86_64".to_owned(), build)].into() };
        assert!(place.build(&launcher).is_none());
        assert_eq!(fs::read_dir(&*folder).unwrap().count(), 1);
    }

    // Läuft als eigener Prozess aus einer Kopie dieser Tests
    #[test]
    #[ignore]
    fn sleeper() {
        std::thread::sleep(Duration::from_secs(20));
    }

    #[test]
    fn replaces_a_running_program() {
        let (folder, config) = (Folder::new(), Folder::new());
        let mut place = place(&folder);
        place.program = folder.join(if cfg!(windows) { "running.exe" } else { "running" });
        fs::copy(std::env::current_exe().unwrap(), &place.program).unwrap();
        for dll in fs::read_dir(std::env::current_exe().unwrap().parent().unwrap()).unwrap().flatten() {
            if dll.path().extension().is_some_and(|end| end == "dll") {
                fs::copy(dll.path(), folder.join(dll.file_name())).unwrap();
            }
        }
        let mut child = Command::new(&place.program).args(["sleeper", "--ignored"]).stdout(Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(child.try_wait().unwrap().is_none());
        if cfg!(windows) {
            assert!(fs::write(&place.program, "x").is_err());
        }
        fs::write(place.beside("new"), "two").unwrap();
        place.swap(&config, "2").unwrap();
        assert!(child.try_wait().unwrap().is_none());
        assert_eq!((text(&place.program), place.old().is_file()), ("two".into(), true));
        child.kill().unwrap();
        child.wait().unwrap();
        place.confirm(&config, "2");
        for _ in 0..30 {
            if !place.old().exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        panic!("old one is still there");
    }
}
