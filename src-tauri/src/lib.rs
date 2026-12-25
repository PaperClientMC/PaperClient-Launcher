mod crash;
mod error;
mod game;
mod import;
mod instance;
mod instances;
mod manifest;
mod modrinth;
mod mods;
mod net;
mod official;
mod profile;
mod settings;
mod shaders;
mod share;
mod social;
#[cfg(test)]
mod testing;
mod update;

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, webview::PageLoadEvent};
use tauri_plugin_dialog::DialogExt;

use crate::{
    error::{Problem, Result},
    game::Game,
    instance::Instance,
    instances::{Contents, Own, Wish},
    manifest::Manifest,
    mods::{Added, Mod},
    official::{Kind, Official},
    settings::Settings,
    shaders::Shaders,
    share::Shared,
    update::{Begin, Place},
};

#[cfg(not(feature = "dev"))]
const VERSION: &str = env!("CARGO_PKG_VERSION");
// Zum Testen vom Selbst-Update, ohne die Nummer im Projekt zu ändern
#[cfg(feature = "dev")]
const VERSION: &str = match option_env!("PAPERCLIENT_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

struct App {
    config: PathBuf,
    place: Option<Place>,
    news: Mutex<Option<&'static str>>,
    settings: Mutex<Settings>,
    manifest: Mutex<Option<(Manifest, bool)>>,
    game: Mutex<Option<Arc<Game>>>,
    busy: tokio::sync::Mutex<()>,
    playing: tokio::sync::Mutex<()>,
}

#[derive(Serialize)]
struct Newer {
    version: String,
    // 0 heißt: hier geht es nur über die Seite
    size: u64,
}

#[derive(Serialize)]
struct Card {
    #[serde(flatten)]
    own: Own,
    mods: usize,
}

#[derive(Serialize)]
struct Overview {
    launcher: &'static str,
    german: bool,
    memory: u64,
    settings: Settings,
    official: Option<Kind>,
    choices: Vec<Kind>,
    elsewhere: bool,
    version: Option<String>,
    minecraft: Option<String>,
    notes: BTreeMap<String, Vec<String>>,
    newer: Option<Newer>,
    news: Option<&'static str>,
    instance: Own,
    instances: Vec<Card>,
    minecrafts: Vec<String>,
    state: &'static str,
    offline: bool,
    bytes: u64,
    game: u64,
    active: usize,
    shader: Option<String>,
    profile: bool,
}

impl App {
    fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    fn official(&self) -> Result<Official> {
        official::choose(&self.settings()).ok_or_else(|| Problem::new("no_launcher", ""))
    }

    fn instance(&self) -> Result<Instance> {
        Ok(self.current()?.2)
    }

    // Womit gerade gearbeitet wird: Minecraft Launcher, gewählte Instanz und ihr Ordner
    fn current(&self) -> Result<(Official, Own, Instance)> {
        let official = self.official()?;
        let own = instances::chosen(&official.data, &self.settings().instance);
        let instance = Instance::new(&official, &own);
        Ok((official, own, instance))
    }

    async fn release(&self, own: &Own) -> Result<Manifest> {
        self.manifest(false).await?.narrow(&own.minecraft).ok_or_else(|| Problem::new("no_client", &own.minecraft))
    }

    async fn minecraft(&self) -> Result<String> {
        let own = self.current()?.1;
        Ok(self.release(&own).await?.minecraft)
    }

    fn select(&self, id: &str) -> Result<()> {
        let mut now = self.settings.lock().unwrap();
        let next = Settings { instance: id.into(), ..now.clone() };
        next.save(&self.config)?;
        *now = next;
        Ok(())
    }

    // Prüft, was sich ändern soll, bevor etwas geschrieben wird
    async fn wish(&self, wish: &Wish, now: &str) -> Result<()> {
        let known = wish.minecraft == now || self.manifest(false).await?.minecrafts().contains(&wish.minecraft);
        if known { Ok(()) } else { Err(Problem::new("no_client", &wish.minecraft)) }
    }

    fn newer(&self, manifest: &Manifest) -> Option<Newer> {
        let launcher = manifest.launcher.as_ref().filter(|l| rank(&l.version) > rank(VERSION))?;
        let build = self.place.as_ref().and_then(|place| place.build(launcher)).filter(|_| !update::refused(&self.config, &launcher.version));
        Some(Newer { version: launcher.version.clone(), size: build.map_or(0, |build| build.size) })
    }

    async fn manifest(&self, fresh: bool) -> Result<Manifest> {
        let known = self.manifest.lock().unwrap().clone();
        if let (Some((manifest, _)), false) = (known, fresh) {
            return Ok(manifest);
        }
        let loaded = manifest::load(&self.config).await?;
        *self.manifest.lock().unwrap() = Some(loaded.clone());
        Ok(loaded.0)
    }

    // Nur zum Vorladen: Geht es nicht, macht der Minecraft Launcher alles selbst
    async fn game(&self, official: &Official, manifest: &Manifest) -> Option<Arc<Game>> {
        let known = self.game.lock().unwrap().clone();
        if known.as_ref().is_some_and(|game| game.id == manifest.id()) {
            return known;
        }
        let game = Arc::new(Game::load(&official.data, manifest, game::LIST, game::OBJECTS).await.ok()?);
        *self.game.lock().unwrap() = Some(game.clone());
        Some(game)
    }

    fn start_work(&self) -> Result<tokio::sync::MutexGuard<'_, ()>> {
        self.busy.try_lock().map_err(|_| Problem::new("busy", ""))
    }

    fn overview(&self) -> Overview {
        let settings = self.settings();
        let official = official::choose(&settings);
        let (whole, fresh) = self.manifest.lock().unwrap().clone().unzip();
        let own = official.as_ref().map_or_else(Own::default, |o| instances::chosen(&o.data, &settings.instance));
        let manifest = whole.clone().and_then(|m| m.narrow(&own.minecraft));
        let cards = official.as_ref().map_or_else(Vec::new, |official| {
            let card = |own: Own| Card { mods: mods::active(&Instance::new(official, &own)), own };
            instances::list(&official.data).into_iter().map(card).collect()
        });
        let (mut state, mut bytes, mut game, mut active) = ("unknown", 0, 0, 0);
        if let (Some(official), Some(manifest)) = (&official, &manifest) {
            let instance = Instance::new(official, &own);
            let missing = instance.missing(manifest);
            let known = self.game.lock().unwrap().clone().filter(|game| game.id == manifest.id());
            game = known.map_or(0, |game| game.bytes(&official.data));
            bytes = game + missing.iter().map(|file| file.size).sum::<u64>();
            let files = instance.state().files;
            state = if files.is_empty() {
                "new"
            } else if missing.is_empty() {
                "ready"
            } else if manifest.files.iter().all(|file| files.get(&file.id) == Some(&file.file)) {
                "broken"
            } else {
                "update"
            };
            active = mods::active(&instance);
        }
        let memory = sysinfo::System::new().map_or(0, |mut system| {
            system.refresh_memory();
            system.total_memory() >> 20
        });
        Overview {
            launcher: VERSION,
            german: german(),
            memory,
            choices: official::find(&settings).iter().map(|o| o.kind).collect(),
            profile: official.as_ref().is_some_and(|o| profile::exists(&o.profiles(), &own.key())),
            shader: official.as_ref().and_then(|o| shaders::active(&Instance::new(o, &own))),
            elsewhere: official.as_ref().is_some_and(Official::elsewhere),
            official: official.map(|o| o.kind),
            settings,
            newer: whole.as_ref().and_then(|m| self.newer(m)),
            news: self.news.lock().unwrap().take(),
            instance: own,
            instances: cards,
            minecrafts: whole.as_ref().map(Manifest::minecrafts).unwrap_or_default(),
            version: manifest.as_ref().map(|m| m.version.clone()),
            minecraft: manifest.as_ref().map(|m| m.minecraft.clone()),
            notes: manifest.map(|m| m.notes).unwrap_or_default(),
            state,
            offline: fresh == Some(false),
            bytes,
            game,
            active,
        }
    }

}

fn meter(handle: &AppHandle, total: u64) -> Box<dyn FnMut(u64) + Send> {
    let handle = handle.clone();
    let (mut done, mut last) = (0, None::<Instant>);
    Box::new(move |more| {
        done += more;
        if done >= total || last.is_none_or(|last| last.elapsed() > Duration::from_millis(50)) {
            last = Some(Instant::now());
            let _ = handle.emit("progress", (done.min(total), total));
        }
    })
}

// Viele haben ein englisches Linux mit deutscher Region
fn german() -> bool {
    cfg!(target_os = "linux") && ["LC_ALL", "LC_MESSAGES", "LANG", "LC_TIME"].iter().any(|key| std::env::var(key).is_ok_and(|v| v.starts_with("de")))
}

// BETA zählt weniger als RELEASE derselben Nummer
fn rank(version: &str) -> (Vec<u32>, u8) {
    let (numbers, suffix) = version.split_once('-').unwrap_or((version, ""));
    let kind = match suffix.to_ascii_uppercase().as_str() {
        "" | "RELEASE" => 2,
        "BETA" => 1,
        _ => 0,
    };
    (numbers.split('.').map(|n| n.parse().unwrap_or(0)).collect(), kind)
}

#[tauri::command]
async fn overview(app: State<'_, App>) -> Result<Overview> {
    static SHOWN: std::sync::Once = std::sync::Once::new();
    // Erst jetzt ist sicher, dass die neue Version auch ein Fenster zeigt
    SHOWN.call_once(|| *app.news.lock().unwrap() = app.place.as_ref().and_then(|place| place.confirm(&app.config, VERSION)));
    Ok(app.overview())
}

#[tauri::command]
async fn refresh(app: State<'_, App>) -> Result<Overview> {
    app.manifest(true).await?;
    if let Ok((official, own, _)) = app.current()
        && let Ok(manifest) = app.release(&own).await
    {
        app.game(&official, &manifest).await;
    }
    Ok(app.overview())
}

// Eigener Speicher der Instanz geht vor
fn memory(settings: Settings, own: &Own) -> Settings {
    Settings { memory: if own.memory > 0 { own.memory } else { settings.memory }, ..settings }
}

#[tauri::command]
async fn play(handle: AppHandle, app: State<'_, App>) -> Result<()> {
    let _playing = app.playing.try_lock().map_err(|_| Problem::new("busy", ""))?;
    let (official, who, instance) = app.current()?;
    if official::running() {
        return Err(Problem::new("open", ""));
    }
    // Eingeschaltet gilt für alle Instanzen, auch für später angelegte
    if roots(&official).iter().any(|root| social::enabled(root)) {
        let _ = social::switch(&instance.root, true);
    }
    let manifest = app.release(&who).await?;
    let own: u64 = instance.missing(&manifest).iter().map(|file| file.size).sum();
    let game = app.game(&official, &manifest).await;
    let mut step = meter(&handle, own + game.as_ref().map_or(0, |game| game.bytes(&official.data)));
    // Das dauert, Mods und Shader bleiben solange bedienbar
    if let Some(game) = game {
        game.fetch(&official.data, &game::others(&official.data), &mut step).await?;
        if official::running() {
            return Err(Problem::new("open", ""));
        }
    }
    let _work = app.busy.lock().await;
    instance.prepare(&official, &who, &manifest, &instance.missing(&manifest), &memory(app.settings(), &who), &mut step).await?;
    official.start()
}

#[tauri::command]
async fn show_official(app: State<'_, App>) -> Result<()> {
    app.official()?.start()
}

#[tauri::command]
async fn official_open() -> bool {
    official::running()
}

#[tauri::command]
async fn repair(handle: AppHandle, app: State<'_, App>) -> Result<Overview> {
    let _playing = app.playing.try_lock().map_err(|_| Problem::new("busy", ""))?;
    let _work = app.start_work()?;
    let (official, who, instance) = app.current()?;
    if official::running() {
        return Err(Problem::new("open", ""));
    }
    app.manifest(true).await?;
    let manifest = app.release(&who).await?;
    let load: Vec<_> = manifest.files.iter().collect();
    let mut step = meter(&handle, load.iter().map(|file| file.size).sum());
    instance.prepare(&official, &who, &manifest, &load, &memory(app.settings(), &who), &mut step).await?;
    Ok(app.overview())
}

#[tauri::command]
async fn remove_profile(app: State<'_, App>) -> Result<Overview> {
    let _work = app.start_work()?;
    if official::running() {
        return Err(Problem::new("open", ""));
    }
    let (official, own, _) = app.current()?;
    official.all_profiles().iter().try_for_each(|file| profile::remove(file, &own.key()))?;
    Ok(app.overview())
}

#[tauri::command]
async fn save_settings(app: State<'_, App>, settings: Settings) -> Result<Overview> {
    {
        let mut now = app.settings.lock().unwrap();
        // Die Auswahl ändert nur select_instance
        let settings = Settings { instance: now.instance.clone(), ..settings };
        settings.save(&app.config)?;
        *now = settings;
    }
    Ok(app.overview())
}

#[tauri::command]
async fn choose_program(handle: AppHandle, app: State<'_, App>) -> Result<Overview> {
    if let Some(path) = handle.dialog().file().blocking_pick_file().and_then(|file| file.into_path().ok()) {
        let mut settings = app.settings();
        settings.program = path.to_string_lossy().into_owned();
        settings.official = "classic".into();
        settings.save(&app.config)?;
        *app.settings.lock().unwrap() = settings;
    }
    Ok(app.overview())
}

#[tauri::command]
async fn select_instance(app: State<'_, App>, id: String) -> Result<Overview> {
    let _playing = app.playing.try_lock().map_err(|_| Problem::new("busy", ""))?;
    let _work = app.busy.lock().await;
    let official = app.official()?;
    instances::find(&official.data, &id).ok_or_else(|| Problem::new("no_instance", &id))?;
    app.select(&id)?;
    Ok(app.overview())
}

#[tauri::command]
async fn create_instance(app: State<'_, App>, wish: Wish) -> Result<Overview> {
    let _playing = app.playing.try_lock().map_err(|_| Problem::new("busy", ""))?;
    let _work = app.busy.lock().await;
    app.wish(&wish, "").await?;
    let own = instances::create(&app.official()?.data, wish)?;
    app.select(&own.id)?;
    Ok(app.overview())
}

#[tauri::command]
async fn edit_instance(app: State<'_, App>, id: String, wish: Wish) -> Result<Overview> {
    let _playing = app.playing.try_lock().map_err(|_| Problem::new("busy", ""))?;
    let _work = app.busy.lock().await;
    let official = app.official()?;
    let now = instances::find(&official.data, &id).ok_or_else(|| Problem::new("no_instance", &id))?;
    app.wish(&wish, &now.minecraft).await?;
    let own = instances::edit(&official.data, &id, wish)?;
    // Sonst überschreibt er es beim Schließen, dann kommt der Name erst mit dem nächsten Start
    if !official::running() {
        for file in official.all_profiles() {
            let _ = profile::rename(&file, &own);
        }
    }
    Ok(app.overview())
}

#[tauri::command]
async fn duplicate_instance(handle: AppHandle, app: State<'_, App>, id: String) -> Result<Overview> {
    let _playing = app.playing.try_lock().map_err(|_| Problem::new("busy", ""))?;
    let _work = app.busy.lock().await;
    let data = app.official()?.data;
    let from = instances::find(&data, &id).ok_or_else(|| Problem::new("no_instance", &id))?;
    if official::playing(&from.folder(&data)) {
        return Err(Problem::new("playing", ""));
    }
    let minecraft = app.manifest(false).await?.minecraft;
    let own = blocking(move || {
        let mut step = None;
        instances::duplicate(&data, &id, &minecraft, &mut |more, total| step.get_or_insert_with(|| meter(&handle, total))(more))
    });
    app.select(&own.await?.id)?;
    Ok(app.overview())
}

#[tauri::command]
async fn instance_contents(app: State<'_, App>, id: String) -> Result<Contents> {
    let data = app.official()?.data;
    blocking(move || instances::contents(&data, &id)).await
}

#[tauri::command]
async fn delete_instance(app: State<'_, App>, id: String) -> Result<Overview> {
    let _playing = app.playing.try_lock().map_err(|_| Problem::new("busy", ""))?;
    let _work = app.busy.lock().await;
    let official = app.official()?;
    let own = instances::find(&official.data, &id).ok_or_else(|| Problem::new("no_instance", &id))?;
    if official::playing(&own.folder(&official.data)) {
        return Err(Problem::new("playing", ""));
    }
    let files = official.all_profiles();
    if files.iter().any(|file| profile::exists(file, &own.key())) && official::running() {
        return Err(Problem::new("open", ""));
    }
    let gone = id.clone();
    blocking(move || {
        instances::delete(&official.data, &gone, |own| files.iter().try_for_each(|file| profile::remove(file, &own.key())))
    })
    .await?;
    if app.settings().instance == id {
        app.select("")?;
    }
    Ok(app.overview())
}

// Alle Ordner, in denen Minecraft liegen kann, der vom gewählten Minecraft Launcher zuerst
fn minecraft_folders(app: &AppHandle, official: &Official) -> Vec<PathBuf> {
    let mut all = vec![official.data.clone()];
    if cfg!(windows) {
        all.extend(app.path().data_dir().map(|dir| dir.join(".minecraft")));
    } else {
        all.extend(app.path().home_dir().map(|dir| dir.join(".minecraft")));
    }
    all
}

#[tauri::command]
async fn import_sources(handle: AppHandle, app: State<'_, App>) -> Result<Vec<import::Source>> {
    let (official, _, instance) = app.current()?;
    let home = handle.path().home_dir().map_err(|error| Problem::new("disk", error))?;
    let folders = minecraft_folders(&handle, &official);
    blocking(move || Ok(import::find(&home, &folders, &instance.root))).await
}

#[tauri::command]
async fn import_run(handle: AppHandle, app: State<'_, App>, id: String, parts: Vec<import::Part>) -> Result<Vec<import::Done>> {
    let _playing = app.playing.try_lock().map_err(|_| Problem::new("busy", ""))?;
    let _work = app.busy.lock().await;
    let (official, _, instance) = app.current()?;
    // Das Spiel schreibt seine Einstellungen beim Beenden, sonst wäre alles wieder weg
    if official::playing(&instance.root) {
        return Err(Problem::new("playing", ""));
    }
    let home = handle.path().home_dir().map_err(|error| Problem::new("disk", error))?;
    let folders = minecraft_folders(&handle, &official);
    blocking(move || {
        let sources = import::find(&home, &folders, &instance.root);
        let source = sources.iter().find(|source| source.id == id).ok_or_else(|| Problem::new("import_gone", ""))?;
        Ok(import::run(source, &parts, &instance.root))
    })
    .await
}

#[derive(Serialize)]
struct Code {
    code: String,
    count: usize,
    unknown: Vec<String>,
}

#[tauri::command]
async fn share_instance(app: State<'_, App>, id: String) -> Result<Code> {
    let official = app.official()?;
    let own = instances::find(&official.data, &id).ok_or_else(|| Problem::new("no_instance", &id))?;
    let minecraft = app.release(&own).await?.minecraft;
    let known = modrinth::identify(&Instance::new(&official, &own), modrinth::API).await?;
    let count = known.mods.len() + known.shaders.len();
    if count > share::MOST {
        return Err(Problem::new("code_long", share::MOST));
    }
    let shared = Shared { name: own.name, color: own.color, minecraft, mods: known.mods, shaders: known.shaders };
    Ok(Code { code: shared.code(), count, unknown: known.unknown })
}

#[derive(Serialize)]
struct Preview {
    #[serde(flatten)]
    shared: Shared,
    items: Vec<modrinth::Item>,
}

#[tauri::command]
async fn read_code(app: State<'_, App>, code: String) -> Result<Preview> {
    let shared = Shared::read(&code).ok_or_else(|| Problem::new("code_bad", ""))?;
    if !app.manifest(false).await?.minecrafts().contains(&shared.minecraft) {
        return Err(Problem::new("code_minecraft", &shared.minecraft));
    }
    let items = modrinth::preview(modrinth::API, &shared).await?;
    Ok(Preview { shared, items })
}

#[tauri::command]
async fn create_shared(handle: AppHandle, app: State<'_, App>, code: String, name: String) -> Result<Overview> {
    let _playing = app.playing.try_lock().map_err(|_| Problem::new("busy", ""))?;
    let _work = app.busy.lock().await;
    let shared = Shared::read(&code).ok_or_else(|| Problem::new("code_bad", ""))?;
    let wish = Wish { name, color: shared.color.clone(), minecraft: shared.minecraft.clone(), memory: 0 };
    app.wish(&wish, "").await?;
    let official = app.official()?;
    let own = instances::create(&official.data, wish)?;
    let mut step = meter(&handle, (shared.mods.len() + shared.shaders.len()) as u64);
    if let Err(error) = modrinth::install_shared(&Instance::new(&official, &own), modrinth::API, &shared, &mut step).await {
        // Eine halbe Instanz hilft niemandem
        let _ = instances::delete(&official.data, &own.id, |_| Ok(()));
        return Err(error);
    }
    app.select(&own.id)?;
    Ok(app.overview())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
}

#[derive(Serialize)]
struct Social {
    state: social::State,
    friends: Vec<social::Friend>,
    places: Vec<social::Place>,
}

fn roots(official: &Official) -> Vec<PathBuf> {
    instances::list(&official.data).iter().map(|own| own.folder(&official.data)).collect()
}

#[tauri::command]
async fn list_places(app: State<'_, App>) -> Result<Social> {
    let (official, _, instance) = app.current()?;
    // Die Freunde gelten für alle Instanzen, am frischesten sind sie, wo zuletzt gespielt wurde
    let all = roots(&official).into_iter().map(|root| social::friends(&root, now()));
    let mut friends = all.max_by_key(|friends| (friends.rank(), friends.until)).unwrap_or_default();
    if let Some(key) = &friends.key {
        let request = net::client().get(format!("https://{}/v1/where", net::HOST)).bearer_auth(key).timeout(Duration::from_secs(8));
        match request.send().await {
            Ok(answer) if answer.status().as_u16() == 401 => friends.state = social::State::Stale,
            Ok(answer) if answer.status().is_success() => {
                if let Ok(answer) = answer.json().await {
                    social::locate(&mut friends.list, &answer);
                }
            }
            // Ohne Verbindung bleiben die Namen stehen
            _ => friends.state = social::State::Offline,
        }
    }
    Ok(Social { state: friends.state, friends: friends.list, places: social::places(&instance.root) })
}

#[tauri::command]
async fn switch_friends(app: State<'_, App>, on: bool) -> Result<()> {
    let official = app.official()?;
    roots(&official).iter().try_for_each(|root| social::switch(root, on))
}

#[tauri::command]
async fn ping_server(address: String) -> Result<Option<(u32, u32)>> {
    blocking(move || Ok(social::ping(&address))).await
}

// Wahr, wenn das Spiel schon läuft und sich selbst verbindet
#[tauri::command]
async fn join_server(app: State<'_, App>, address: String, wait: bool) -> Result<bool> {
    let root = app.instance()?.root;
    let playing = official::playing(&root);
    if playing || wait {
        social::join(&root, &address, now())?;
    }
    Ok(playing)
}

async fn blocking<T: Send + 'static>(job: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(job).await.map_err(|error| Problem::new("disk", error))?
}

#[tauri::command]
async fn update_launcher(handle: AppHandle, app: State<'_, App>) -> Result<()> {
    let _playing = app.playing.try_lock().map_err(|_| Problem::new("busy", ""))?;
    let _work = app.start_work()?;
    let manifest = app.manifest(false).await?;
    let none = || Problem::new("update_place", "");
    // Nur nach vorn, und nichts, was hier schon einmal nicht lief
    app.newer(&manifest).filter(|newer| newer.size > 0).ok_or_else(none)?;
    let launcher = manifest.launcher.as_ref().ok_or_else(none)?;
    let place = app.place.clone().ok_or_else(none)?;
    let build = place.build(launcher).ok_or_else(none)?;
    place.fetch(build, &launcher.version, &mut meter(&handle, build.size)).await?;
    let (config, version, instance) = (app.config.clone(), launcher.version.clone(), handle.clone());
    blocking(move || {
        place.swap(&config, &version)?;
        // Sonst hält die neue Version sich für die zweite und geht gleich wieder zu
        tauri_plugin_single_instance::destroy(&instance);
        place.start().map_err(|error| {
            let _ = place.swap_back();
            update::unmark(&config);
            Problem::new("update_broken", error)
        })
    })
    .await?;
    handle.exit(0);
    Ok(())
}

#[tauri::command]
async fn list_mods(app: State<'_, App>) -> Result<Vec<Mod>> {
    mods::list(&app.instance()?)
}

#[tauri::command]
async fn toggle_mod(app: State<'_, App>, file: String, on: bool) -> Result<()> {
    let _work = app.busy.lock().await;
    let instance = app.instance()?;
    if on && shaders::is_iris(&instance, &file)? {
        let minecraft = app.minecraft().await?;
        return shaders::start(&instance, modrinth::API, &minecraft).await;
    }
    mods::toggle(&instance, &file, on)?;
    shaders::settle(&instance)
}

#[tauri::command]
async fn remove_mod(app: State<'_, App>, file: String) -> Result<()> {
    let _work = app.busy.lock().await;
    let instance = app.instance()?;
    mods::remove(&instance, &file)?;
    shaders::settle(&instance)
}

#[tauri::command]
async fn list_shaders(app: State<'_, App>) -> Result<Shaders> {
    shaders::list(&app.instance()?)
}

#[tauri::command]
async fn use_shader(app: State<'_, App>, file: String) -> Result<Shaders> {
    let _work = app.busy.lock().await;
    let instance = app.instance()?;
    if file.is_empty() {
        shaders::choose(&instance, None)?;
    } else {
        let minecraft = app.minecraft().await?;
        shaders::turn_on(&instance, modrinth::API, &minecraft, &file).await?;
    }
    shaders::list(&instance)
}

#[tauri::command]
async fn shader_loader(app: State<'_, App>, on: bool) -> Result<Shaders> {
    let _work = app.busy.lock().await;
    let instance = app.instance()?;
    if on {
        let minecraft = app.minecraft().await?;
        shaders::start(&instance, modrinth::API, &minecraft).await?;
    } else {
        shaders::rest(&instance)?;
    }
    shaders::list(&instance)
}

#[tauri::command]
async fn remove_shader(app: State<'_, App>, file: String) -> Result<Shaders> {
    let _work = app.busy.lock().await;
    let instance = app.instance()?;
    shaders::remove(&instance, &file)?;
    shaders::list(&instance)
}

#[tauri::command]
async fn add_files(app: State<'_, App>, paths: Vec<PathBuf>) -> Result<Added> {
    let _work = app.busy.lock().await;
    let instance = app.instance()?;
    let added = mods::add(&instance, &paths)?;
    shaders::settle(&instance)?;
    Ok(added)
}

#[tauri::command]
async fn pick_files(handle: AppHandle, app: State<'_, App>, kind: modrinth::Kind) -> Result<Added> {
    let (name, ending) = if kind == modrinth::Kind::Mod { ("Fabric", "jar") } else { ("Shader", "zip") };
    let files = handle.dialog().file().add_filter(name, &[ending]).blocking_pick_files().unwrap_or_default();
    let paths: Vec<PathBuf> = files.into_iter().filter_map(|file| file.into_path().ok()).collect();
    if paths.is_empty() { Ok(Added::default()) } else { add_files(app, paths).await }
}

#[tauri::command]
async fn search(app: State<'_, App>, kind: modrinth::Kind, query: String, offset: u32) -> Result<modrinth::Page> {
    let minecraft = app.minecraft().await?;
    modrinth::search(&app.instance()?, modrinth::API, &minecraft, kind, &query, offset).await
}

#[tauri::command]
async fn install(app: State<'_, App>, kind: modrinth::Kind, project: String) -> Result<usize> {
    let _work = app.start_work()?;
    let minecraft = app.minecraft().await?;
    modrinth::install(&app.instance()?, modrinth::API, &minecraft, kind, &project).await
}

#[tauri::command]
async fn find_updates(app: State<'_, App>, kind: modrinth::Kind) -> Result<BTreeMap<String, String>> {
    let minecraft = app.minecraft().await?;
    modrinth::updates(&app.instance()?, modrinth::API, &minecraft, kind).await
}

#[tauri::command]
async fn update(app: State<'_, App>, kind: modrinth::Kind) -> Result<usize> {
    let _work = app.start_work()?;
    let minecraft = app.minecraft().await?;
    modrinth::upgrade(&app.instance()?, modrinth::API, &minecraft, kind).await
}

#[tauri::command]
async fn last_crash(app: State<'_, App>) -> Result<Option<crash::Crash>> {
    crash::last(&app.instance()?)
}

#[tauri::command]
async fn dismiss_crash(app: State<'_, App>, time: u64) -> Result<()> {
    crash::dismiss(&app.instance()?, time)
}

#[tauri::command]
async fn open_game_folder(app: State<'_, App>) -> Result<()> {
    let folder = app.instance()?.root;
    std::fs::create_dir_all(&folder)?;
    show(folder.as_os_str())
}

#[tauri::command]
async fn open_link(app: State<'_, App>, name: String) -> Result<()> {
    let link = match name.as_str() {
        "discord" => "https://dc.gg/paperstream".to_owned(),
        "website" => "https://paperstream.dev".to_owned(),
        "minecraft" => "https://www.minecraft.net/download".to_owned(),
        "launcher" => app.manifest(false).await?.launcher.map(|l| l.page).unwrap_or_default(),
        slug => format!("https://modrinth.com/project/{}", slug.replace(|c: char| !c.is_ascii_alphanumeric() && !"-_".contains(c), "")),
    };
    show(link.as_ref())
}

#[cfg(target_os = "linux")]
fn show(target: &OsStr) -> Result<()> {
    let mut command = std::process::Command::new("xdg-open");
    command.arg(target);
    Ok(official::spawn(command)?)
}

#[cfg(windows)]
fn show(target: &OsStr) -> Result<()> {
    tauri_plugin_opener::open_url(target.to_string_lossy(), None::<&str>).map_err(|error| Problem::new("disk", error))
}

fn config(app: &AppHandle) -> tauri::Result<PathBuf> {
    #[cfg(feature = "dev")]
    if let Some(folder) = std::env::var_os("PAPERCLIENT_CONFIG") {
        return Ok(folder.into());
    }
    app.path().app_config_dir()
}

pub fn run() {
    if std::env::args_os().nth(1).is_some_and(|arg| arg == update::PROBE) {
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "{VERSION}");
        return;
    }
    let place = Place::here();
    let starting = place.clone();
    // WebKit bleibt mit dem Treiber von NVIDIA sonst manchmal leer
    #[cfg(target_os = "linux")]
    if std::path::Path::new("/proc/driver/nvidia/version").exists() && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(
            // Nach der Prüfung auf ein zweites Fenster, aber vor dem ersten eigenen
            tauri::plugin::Builder::<tauri::Wry>::new("comeback")
                .setup(move |app, _| {
                    if let Some(place) = starting
                        && place.begin(&config(app)?, VERSION) == Begin::Back
                    {
                        tauri_plugin_single_instance::destroy(app);
                        if place.start().is_ok() {
                            std::process::exit(0);
                        }
                    }
                    Ok(())
                })
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let config = config(app.handle())?;
            app.manage(App {
                settings: Mutex::new(Settings::load(&config)),
                config,
                place,
                news: Mutex::new(None),
                manifest: Mutex::new(None),
                game: Mutex::new(None),
                busy: tokio::sync::Mutex::new(()),
                playing: tokio::sync::Mutex::new(()),
            });
            // Hängt die Seite, kommt das Fenster trotzdem
            let window = app.get_webview_window("main").expect("window");
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(6));
                let _ = window.show();
            });
            Ok(())
        })
        .on_page_load(|webview, load| {
            if load.event() == PageLoadEvent::Finished {
                let _ = webview.window().show();
            }
        })
        .invoke_handler(tauri::generate_handler![
            overview,
            refresh,
            play,
            show_official,
            official_open,
            repair,
            remove_profile,
            save_settings,
            choose_program,
            select_instance,
            create_instance,
            edit_instance,
            duplicate_instance,
            instance_contents,
            delete_instance,
            import_sources,
            import_run,
            share_instance,
            read_code,
            create_shared,
            list_places,
            switch_friends,
            ping_server,
            join_server,
            update_launcher,
            list_mods,
            toggle_mod,
            remove_mod,
            list_shaders,
            use_shader,
            shader_loader,
            remove_shader,
            add_files,
            pick_files,
            search,
            install,
            find_updates,
            update,
            last_crash,
            dismiss_crash,
            open_game_folder,
            open_link
        ])
        .run(tauri::generate_context!())
        .expect("window");
}

#[cfg(test)]
mod tests {
    use super::rank;

    #[test]
    fn compares_versions() {
        assert!(rank("0.1.0-RELEASE") > rank("0.1.0-BETA"));
        assert!(rank("0.10.0-BETA") > rank("0.9.3-RELEASE"));
        assert!(rank("0.1.0") == rank("0.1.0-RELEASE"));
        assert!(rank("0.1.0-ALPHA") < rank("0.1.0-BETA"));
    }
}
