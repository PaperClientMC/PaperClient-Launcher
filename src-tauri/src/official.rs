use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::SystemTime,
};

use serde::Serialize;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::{
    error::{Problem, Result},
    settings::Settings,
};

#[cfg(windows)]
const STORE: &str = "Microsoft.4297127D64EC6_8wekyb3d8bbwe";
#[cfg(target_os = "linux")]
const FLATPAK: &str = "com.mojang.Minecraft";

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Classic,
    #[cfg_attr(not(windows), allow(dead_code))]
    Store,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Flatpak,
}

#[derive(Clone, Debug)]
pub struct Official {
    pub kind: Kind,
    pub data: PathBuf,
    program: PathBuf,
}

impl Official {
    pub fn profiles(&self) -> PathBuf {
        self.data.join(match self.kind {
            Kind::Store => "launcher_profiles_microsoft_store.json",
            _ => "launcher_profiles.json",
        })
    }

    // Store und normaler Launcher teilen sich den Ordner, haben aber je eine eigene Datei. Die eigene kommt
    // zuletzt, damit sie die neuere bleibt
    pub fn all_profiles(&self) -> Vec<PathBuf> {
        let own = self.profiles();
        let both = ["launcher_profiles.json", "launcher_profiles_microsoft_store.json"].map(|name| self.data.join(name));
        both.into_iter().filter(|file| *file != own && file.is_file()).chain([own.clone()]).collect()
    }

    pub fn start(&self) -> Result<()> {
        let command = match self.kind {
            Kind::Classic => {
                let mut command = Command::new(&self.program);
                if let Some(folder) = self.program.parent() {
                    command.current_dir(folder);
                }
                command
            }
            #[cfg(windows)]
            Kind::Store => {
                let mut command = Command::new("explorer.exe");
                command.arg(format!("shell:AppsFolder\\{STORE}!Minecraft"));
                command
            }
            #[cfg(target_os = "linux")]
            Kind::Flatpak => {
                let mut command = Command::new("flatpak");
                command.args(["run", FLATPAK]);
                command
            }
            #[allow(unreachable_patterns)]
            _ => return Err(Problem::new("no_launcher", "")),
        };
        spawn(command).map_err(|error| Problem::new("no_launcher", error))
    }

    // Der Minecraft Launcher öffnet die Seite vom letzten Mal, das kann auch Bedrock sein
    pub fn elsewhere(&self) -> bool {
        let text = std::fs::read_to_string(self.data.join(match self.kind {
            Kind::Store => "launcher_ui_state_microsoft_store.json",
            _ => "launcher_ui_state.json",
        }));
        text.is_ok_and(|text| other_game(&text))
    }

    fn used(&self) -> Option<SystemTime> {
        self.profiles().metadata().ok()?.modified().ok()
    }
}

// Das andere Programm läuft weiter, wenn der Launcher zugeht
pub fn spawn(mut command: Command) -> std::io::Result<()> {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        clean(&mut command);
    }
    let mut child = command.spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn find(settings: &Settings) -> Vec<Official> {
    #[cfg(feature = "dev")]
    if let (Some(data), Some(program)) = (env::var_os("PAPERCLIENT_DATA"), env::var_os("PAPERCLIENT_PROGRAM")) {
        return vec![Official { kind: Kind::Classic, data: data.into(), program: program.into() }];
    }
    let own = Path::new(&settings.program);
    let own = own.is_file().then(|| own.to_path_buf());
    installed(own).unwrap_or_default()
}

pub fn choose(settings: &Settings) -> Option<Official> {
    let mut all = find(settings);
    if let Some(at) = all.iter().position(|o| format!("{:?}", o.kind).eq_ignore_ascii_case(&settings.official)) {
        return Some(all.swap_remove(at));
    }
    // Bei mehreren gewinnt der zuletzt benutzte
    all.into_iter().rev().max_by_key(Official::used)
}

#[cfg(windows)]
fn installed(own: Option<PathBuf>) -> Option<Vec<Official>> {
    let data = PathBuf::from(env::var_os("APPDATA")?).join(".minecraft");
    let mut all = Vec::new();
    if in_store() {
        all.push(Official { kind: Kind::Store, data: data.clone(), program: PathBuf::new() });
    }
    let program = own.or_else(|| {
        let roots = ["ProgramFiles(x86)", "ProgramFiles"].iter().filter_map(env::var_os).map(PathBuf::from);
        chosen_folder()
            .into_iter()
            .chain(roots)
            .flat_map(|root| [root.join("Minecraft Launcher"), root])
            .map(|folder| folder.join("MinecraftLauncher.exe"))
            .find(|program| program.is_file())
    });
    if let Some(program) = program {
        all.push(Official { kind: Kind::Classic, data, program });
    }
    Some(all)
}

// Der Ordner allein reicht nicht, er kann nach dem Deinstallieren liegen bleiben
#[cfg(windows)]
fn in_store() -> bool {
    use windows_sys::Win32::{Foundation::ERROR_SUCCESS, Storage::Packaging::Appx::GetPackagesByPackageFamily};

    let Some(local) = env::var_os("LOCALAPPDATA") else { return false };
    let family: Vec<u16> = STORE.encode_utf16().chain([0]).collect();
    let (mut count, mut length) = (0, 0);
    let none = std::ptr::null_mut();
    // Ohne Puffer heißt Erfolg: kein Paket gefunden
    let answer = unsafe { GetPackagesByPackageFamily(family.as_ptr(), &mut count, none, &mut length, std::ptr::null_mut()) };
    answer != ERROR_SUCCESS && Path::new(&local).join("Packages").join(STORE).is_dir()
}

// Den Zielordner merkt sich das Setup von Mojang in der Registry
#[cfg(windows)]
fn chosen_folder() -> Option<PathBuf> {
    use windows_sys::{
        Win32::{
            Foundation::ERROR_SUCCESS,
            System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW},
        },
        w,
    };

    let key = w!("Software\\Mojang\\InstalledProducts\\Minecraft Launcher");
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    let answer = unsafe {
        let none = std::ptr::null_mut();
        RegGetValueW(HKEY_CURRENT_USER, key, w!("InstallLocation"), RRF_RT_REG_SZ, none, text.as_mut_ptr().cast(), &mut size)
    };
    let end = text.iter().position(|c| *c == 0)?;
    (answer == ERROR_SUCCESS && end > 0).then(|| String::from_utf16_lossy(&text[..end]).into())
}

#[cfg(target_os = "linux")]
fn installed(own: Option<PathBuf>) -> Option<Vec<Official>> {
    let home = PathBuf::from(env::var_os("HOME")?);
    let mut all = Vec::new();
    let program = own.or_else(|| {
        let path = env::var_os("PATH").unwrap_or_default();
        let mut folders: Vec<PathBuf> = env::split_paths(&path).collect();
        folders.push("/opt/minecraft-launcher".into());
        folders.iter().map(|folder| folder.join("minecraft-launcher")).find(|program| program.is_file())
    });
    if let Some(program) = program {
        all.push(Official { kind: Kind::Classic, data: home.join(".minecraft"), program });
    }
    let roots = [PathBuf::from("/var/lib/flatpak/app"), home.join(".local/share/flatpak/app")];
    if roots.iter().any(|root| root.join(FLATPAK).is_dir()) {
        let data = home.join(".var/app").join(FLATPAK).join(".minecraft");
        all.push(Official { kind: Kind::Flatpak, data, program: PathBuf::new() });
    }
    Some(all)
}

#[cfg(test)]
impl Official {
    pub fn test(data: PathBuf) -> Self {
        Self { kind: Kind::Classic, data, program: PathBuf::new() }
    }
}

fn other_game(text: &str) -> bool {
    let after = text.split_once("lastVisitedGame").map_or("", |(_, after)| after);
    let game: String = after.trim_start_matches(|c| "\\\": ".contains(c)).chars().take_while(char::is_ascii_alphanumeric).collect();
    !game.is_empty() && !game.eq_ignore_ascii_case("java")
}

pub fn running() -> bool {
    let Ok(mut system) = System::new() else { return false };
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    system.processes().values().any(|process| {
        let name = process.name().to_string_lossy().to_lowercase();
        // Linux kürzt Namen auf 15 Zeichen
        name.starts_with("minecraft-launc") || name == "minecraftlauncher.exe" || name == "minecraft.exe"
    })
}

// Minecraft bekommt den Spielordner als eigenes Argument
pub fn playing(folder: &Path) -> bool {
    let Ok(mut system) = System::new() else { return false };
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always));
    system.processes().values().any(|process| process.cmd().windows(2).any(|pair| pair[0] == "--gameDir" && Path::new(&pair[1]) == folder))
}

// Ein AppImage vererbt seine eigenen Bibliothekspfade, damit startet der andere Launcher nicht
#[cfg(target_os = "linux")]
fn clean(command: &mut Command) {
    let Some(own) = env::var_os("APPDIR").filter(|dir| !dir.is_empty()) else { return };
    let own = own.to_string_lossy().into_owned();
    for (key, value) in env::vars_os() {
        let value = value.to_string_lossy();
        if !value.contains(&own) {
            continue;
        }
        let rest: Vec<&str> = value.split(':').filter(|part| !part.is_empty() && !part.contains(&own)).collect();
        if rest.is_empty() {
            command.env_remove(key);
        } else {
            command.env(key, rest.join(":"));
        }
    }
    for key in ["APPDIR", "APPIMAGE", "ARGV0", "OWD", "GDK_BACKEND"] {
        command.env_remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::other_game;

    #[test]
    fn knows_the_last_page() {
        let state = |game: &str| format!(r#"{{"data" : {{"UiSettings" : "{{\"lastVisitedGame\":\"{game}\",\"animate\":{{}}}}"}}}}"#);
        assert!(other_game(&state("bedrock")));
        assert!(!other_game(&state("java")));
        assert!(!other_game("{}"));
    }
}
