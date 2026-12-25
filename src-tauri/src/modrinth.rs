use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::PathBuf,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    error::{Problem, Result},
    instance::{Instance, Source, gone},
    manifest::legacy,
    mods::{self, fixed, keep_only, places, safe},
    net,
    shaders::{self, IRIS, SODIUM},
    share::{self, Shared},
};

pub const API: &str = "https://api.modrinth.com/v2";
const CDN: &str = "https://cdn.modrinth.com/";
const FABRIC_API: &str = "P7dR8mSH";
const NEOLUX: &str = "WWnqhWeH";
const PAGE: u32 = 20;

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Mod,
    Shader,
}

impl Kind {
    fn ending(self) -> &'static str {
        if self == Self::Mod { ".jar" } else { ".zip" }
    }

    fn loader(self, minecraft: &str) -> &'static str {
        match self {
            Self::Mod if legacy(minecraft) => "forge",
            Self::Mod => "fabric",
            Self::Shader => "iris",
        }
    }

    // Eine Mod kann auch ausgeschaltet daliegen, ein Shaderpack nicht
    fn spots(self, instance: &Instance, file: &str) -> Result<Vec<PathBuf>> {
        Ok(match self {
            Self::Mod => <[PathBuf; 2]>::from(places(instance, file)?).into(),
            Self::Shader => vec![shaders::place(instance, file)?],
        })
    }
}

#[derive(Deserialize)]
struct Found {
    hits: Vec<Hit>,
    total_hits: u32,
}

#[derive(Deserialize, Serialize)]
pub struct Hit {
    project_id: String,
    slug: String,
    title: String,
    description: String,
    author: String,
    downloads: u64,
    icon_url: Option<String>,
    #[serde(skip_deserializing)]
    installed: bool,
}

#[derive(Serialize)]
pub struct Page {
    hits: Vec<Hit>,
    more: bool,
}

#[derive(Deserialize)]
struct Project {
    title: String,
    icon_url: Option<String>,
}

#[derive(Clone, Deserialize)]
pub struct Version {
    id: String,
    project_id: String,
    version_number: String,
    version_type: String,
    date_published: String,
    game_versions: Vec<String>,
    files: Vec<VersionFile>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
}

#[derive(Clone, Deserialize)]
struct VersionFile {
    url: String,
    filename: String,
    primary: bool,
    size: u64,
    hashes: Hashes,
}

#[derive(Clone, Deserialize)]
struct Hashes {
    sha512: String,
}

#[derive(Clone, Deserialize)]
struct Dependency {
    project_id: Option<String>,
    version_id: Option<String>,
    dependency_type: String,
}

impl Version {
    fn main(&self, kind: Kind) -> Result<&VersionFile> {
        let file = self.files.iter().find(|f| f.primary).or(self.files.first()).filter(|f| f.filename.ends_with(kind.ending()));
        let file = file.filter(|f| cfg!(test) || f.url.starts_with(CDN));
        file.ok_or_else(|| Problem::new("no_version", &self.project_id))
    }

    fn needs(&self) -> Vec<(String, Option<String>)> {
        let needs = self.dependencies.iter().filter(|d| d.dependency_type == "required");
        needs.filter_map(|d| Some((d.project_id.clone()?, d.version_id.clone().filter(|_| self.pins(d))))).collect()
    }

    // Iris nennt sein Sodium genau, mit einem anderen startet das Spiel oft nicht
    fn pins(&self, needed: &Dependency) -> bool {
        self.project_id == IRIS.1 && needed.project_id.as_deref() == Some(SODIUM.1)
    }

    fn sodium(&self) -> Option<String> {
        self.needs().into_iter().find(|(project, _)| project == SODIUM.1)?.1
    }

    fn fits(&self, minecraft: &str) -> bool {
        self.game_versions.iter().any(|version| version == minecraft)
    }
}

pub async fn search(instance: &Instance, api: &str, minecraft: &str, kind: Kind, query: &str, offset: u32) -> Result<Page> {
    let ask = |mut facets: Vec<Value>| {
        facets.push(json!([format!("versions:{minecraft}")]));
        facets.extend(match kind {
            Kind::Mod => vec![json!(["project_type:mod"]), json!([format!("categories:{}", kind.loader(minecraft))]), json!(["client_side:required", "client_side:optional"])],
            Kind::Shader => vec![json!(["project_type:shader"]), json!(["categories:iris"])],
        });
        found(net::client().get(format!("{api}/search")).query(&[
            ("query", query),
            ("facets", &json!(facets).to_string()),
            ("offset", &offset.to_string()),
            ("limit", &PAGE.to_string()),
        ]))
    };
    let all = kind == Kind::Shader && query.trim().is_empty();
    let first = (all && offset == 0).then(|| tauri::async_runtime::spawn(ask(vec![json!([format!("project_id:{NEOLUX}")])])));
    let Found { mut hits, total_hits } = ask(Vec::new()).await?;
    let more = offset + PAGE < total_hits && !hits.is_empty();
    let first = match first {
        Some(first) => first.await.ok().and_then(Result::ok).map_or(Vec::new(), |found| found.hits),
        None => Vec::new(),
    };
    let double = all && (offset > 0 || !first.is_empty());
    hits.retain(|hit| hit.project_id != FABRIC_API && !(double && hit.project_id == NEOLUX));
    hits.splice(0..0, first);
    let mut state = instance.state();
    for hit in &mut hits {
        hit.installed = state.of(kind).values().any(|source| source.project == hit.project_id);
    }
    Ok(Page { hits, more })
}

async fn found(request: reqwest::RequestBuilder) -> Result<Found> {
    Ok(request.send().await?.error_for_status()?.json().await?)
}

pub async fn install(instance: &Instance, api: &str, minecraft: &str, kind: Kind, project: &str) -> Result<usize> {
    if kind == Kind::Shader {
        let pack = newest(api, minecraft, kind, project).await?;
        pack.main(kind)?;
        let loader = loader(instance, api, minecraft).await?;
        swap(instance, api, &loader, true).await?;
        let file = place(instance, api, kind, &pack, None).await?;
        shaders::choose(instance, Some(&file))?;
        return Ok(1 + loader.len());
    }
    let mut there = present(instance, api).await?;
    there.remove(project);
    let exact = match there.get(IRIS.1) {
        Some(Some(iris)) if project == SODIUM.1 => exactly(api, iris).await?.sodium(),
        _ => None,
    };
    let chosen = resolve(api, minecraft, vec![(project.to_owned(), exact)], there).await?;
    if chosen.iter().any(|version| version.project_id == IRIS.1) {
        swap(instance, api, &chosen, true).await?;
        return Ok(chosen.len());
    }
    for version in chosen.iter().rev() {
        place(instance, api, kind, version, None).await?;
    }
    Ok(chosen.len())
}

#[derive(Default)]
pub struct Known {
    pub mods: Vec<String>,
    pub shaders: Vec<String>,
    // Gibt es auf Modrinth nicht, die kommen beim Teilen nicht mit
    pub unknown: Vec<String>,
}

// Womit ein Freund dieselbe Instanz bekommt
pub async fn identify(instance: &Instance, api: &str) -> Result<Known> {
    let mut all = Known::default();
    let shaders = hashes(instance, Kind::Shader)?;
    let mut mods = hashes(instance, Kind::Mod)?;
    let listed = mods::list(instance)?;
    // Der Shader-Loader gehört auch ausgeschaltet dazu, sonst fehlt er für die Shader
    let loader = |id: &str| !shaders.is_empty() && [IRIS.0, SODIUM.0].contains(&id);
    mods.retain(|_, file| listed.iter().any(|m| m.file == *file && (m.enabled || loader(&m.id))));
    for (kind, files) in [(Kind::Mod, mods), (Kind::Shader, shaders)] {
        let mut found = ask(api, "version_files", &files.keys().cloned().collect::<Vec<_>>(), json!({})).await?;
        for (hash, file) in files {
            match found.remove(&hash).map(|version| version.id).filter(|id| share::id(id)) {
                Some(id) if kind == Kind::Mod => all.mods.push(id),
                Some(id) => all.shaders.push(id),
                None => all.unknown.push(file),
            }
        }
    }
    Ok(all)
}

#[derive(Serialize)]
pub struct Item {
    title: String,
    icon_url: Option<String>,
    shader: bool,
}

#[derive(Deserialize)]
struct Titled {
    id: String,
    title: String,
    icon_url: Option<String>,
}

// Prüft einen Code von Freunden und nennt, was darin steckt
pub async fn preview(api: &str, shared: &Shared) -> Result<Vec<Item>> {
    let versions = shared_versions(api, shared).await?;
    let ids: Vec<&str> = versions.iter().map(|(_, version)| version.project_id.as_str()).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let projects: Vec<Titled> =
        net::client().get(format!("{api}/projects")).query(&[("ids", json!(ids).to_string())]).send().await?.error_for_status()?.json().await?;
    let mut items = Vec::new();
    for (kind, version) in &versions {
        if let Some(project) = projects.iter().find(|project| project.id == version.project_id) {
            items.push(Item { title: project.title.clone(), icon_url: project.icon_url.clone(), shader: *kind == Kind::Shader });
        }
    }
    Ok(items)
}

pub async fn install_shared(instance: &Instance, api: &str, shared: &Shared, step: &mut impl FnMut(u64)) -> Result<()> {
    for (kind, version) in shared_versions(api, shared).await? {
        place(instance, api, kind, &version, None).await?;
        step(1);
    }
    Ok(())
}

async fn shared_versions(api: &str, shared: &Shared) -> Result<Vec<(Kind, Version)>> {
    let ids: Vec<&String> = shared.mods.iter().chain(&shared.shaders).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let request = net::client().get(format!("{api}/versions")).query(&[("ids", json!(ids).to_string())]);
    let found: Vec<Version> = request.send().await?.error_for_status()?.json().await?;
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    for (kind, ids) in [(Kind::Mod, &shared.mods), (Kind::Shader, &shared.shaders)] {
        for id in ids {
            let version = found.iter().find(|version| version.id == *id).ok_or_else(|| Problem::new("code_gone", ""))?;
            // Fabric API bringt PaperClient selbst mit
            if version.project_id == FABRIC_API || !seen.insert(version.id.clone()) {
                continue;
            }
            version.main(kind)?;
            all.push((kind, version.clone()));
        }
    }
    Ok(all)
}

// Was für Shader noch fehlt oder nicht zusammenpasst
pub async fn loader(instance: &Instance, api: &str, minecraft: &str) -> Result<Vec<Version>> {
    let mut there = match present(instance, api).await {
        // Ohne Verbindung muss reichen, was da ist
        Err(_) if shaders::complete(instance)? => return Ok(Vec::new()),
        there => there?,
    };
    let iris = there.remove(IRIS.1);
    if let (Some(iris), Some(sodium)) = (&iris, there.get(SODIUM.1))
        && matched(api, minecraft, iris, sodium).await
    {
        return Ok(Vec::new());
    }
    let (_, wanted) = if iris == Some(None) { SODIUM } else { IRIS };
    let mut chosen = resolve(api, minecraft, vec![(wanted.to_owned(), None)], there).await?;
    chosen.retain(|version| iris != Some(Some(version.id.clone())));
    Ok(chosen)
}

async fn matched(api: &str, minecraft: &str, iris: &Option<String>, sodium: &Option<String>) -> bool {
    let (Some(iris), Some(sodium)) = (iris, sodium) else { return true };
    let Ok(iris) = exactly(api, iris).await else { return true };
    iris.fits(minecraft) && iris.sodium().is_none_or(|exact| exact == *sodium)
}

// Iris ruht, bis alles da ist. Bricht es ab, startet das Spiel wenigstens ohne Shader
pub async fn swap(instance: &Instance, api: &str, loader: &[Version], on: bool) -> Result<()> {
    if !loader.is_empty() {
        shaders::rest(instance)?;
    }
    for version in loader.iter().rev() {
        let old = instance.state().mods.into_iter().find(|(_, source)| source.project == version.project_id);
        place(instance, api, Kind::Mod, version, old.as_ref().map(|(file, _)| file.as_str())).await?;
    }
    if on { shaders::wake(instance) } else { shaders::rest(instance) }
}

pub async fn updates(instance: &Instance, api: &str, minecraft: &str, kind: Kind) -> Result<BTreeMap<String, String>> {
    let all = outdated(instance, api, minecraft, kind).await?;
    Ok(all.into_iter().map(|(file, version)| (file, version.version_number)).collect())
}

// Klappt eine Datei nicht, kommen die anderen trotzdem dran
pub async fn upgrade(instance: &Instance, api: &str, minecraft: &str, kind: Kind) -> Result<usize> {
    let all = outdated(instance, api, minecraft, kind).await?;
    let mut problem = None;
    for (file, version) in &all {
        if let Err(error) = renew(instance, api, minecraft, kind, file, version).await {
            problem = Some(error);
        }
    }
    problem.map_or(Ok(all.len()), Err)
}

async fn renew(instance: &Instance, api: &str, minecraft: &str, kind: Kind, file: &str, version: &Version) -> Result<()> {
    if kind == Kind::Mod {
        let mut there = present(instance, api).await?;
        there.insert(version.project_id.clone(), Some(version.id.clone()));
        let mut libraries = resolve(api, minecraft, version.needs(), there).await?;
        if version.project_id == IRIS.1 {
            libraries.insert(0, version.clone());
            return swap(instance, api, &libraries, shaders::ready(instance)?).await;
        }
        for library in libraries.iter().rev() {
            place(instance, api, kind, library, None).await?;
        }
    }
    place(instance, api, kind, version, Some(file)).await?;
    Ok(())
}

// Erst alles klären, dann laden: so bleibt nie eine Mod ohne ihre Bibliothek liegen
async fn resolve(
    api: &str,
    minecraft: &str,
    mut queue: Vec<(String, Option<String>)>,
    mut there: HashMap<String, Option<String>>,
) -> Result<Vec<Version>> {
    let mut chosen: Vec<Version> = Vec::new();
    while let Some((project, exact)) = queue.pop() {
        if there.get(&project).is_some_and(|now| exact.is_none() || now.is_none() || *now == exact) {
            continue;
        }
        let version = match &exact {
            Some(id) => exactly(api, id).await?,
            None => newest(api, minecraft, Kind::Mod, &project).await?,
        };
        version.main(Kind::Mod)?;
        queue.extend(version.needs());
        chosen.retain(|other| other.project_id != version.project_id);
        there.insert(project, Some(version.id.clone()));
        chosen.push(version);
    }
    Ok(chosen)
}

async fn exactly(api: &str, id: &str) -> Result<Version> {
    Ok(net::client().get(format!("{api}/version/{id}")).send().await?.error_for_status()?.json().await?)
}

async fn newest(api: &str, minecraft: &str, kind: Kind, project: &str) -> Result<Version> {
    let all = versions(api, minecraft, kind, project).await?;
    let stable = all.iter().find(|v| v.version_type == "release").cloned();
    stable.or(all.into_iter().next()).ok_or_else(|| Problem::new("no_version", project))
}

async fn versions(api: &str, minecraft: &str, kind: Kind, project: &str) -> Result<Vec<Version>> {
    if !project.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)) {
        return Err(Problem::new("no_version", project));
    }
    let request = net::client().get(format!("{api}/project/{project}/version")).query(&[
        ("loaders", json!([kind.loader(minecraft)]).to_string()),
        ("game_versions", json!([minecraft]).to_string()),
        ("include_changelog", "false".to_owned()),
    ]);
    Ok(request.send().await?.error_for_status()?.json().await?)
}

// Projekt und Version von allem, was schon da ist, auch von Hand abgelegt
async fn present(instance: &Instance, api: &str) -> Result<HashMap<String, Option<String>>> {
    let state = instance.state();
    let mut all: HashMap<_, _> = state.mods.values().map(|source| (source.project.clone(), Some(source.version.clone()))).collect();
    all.insert(FABRIC_API.into(), None);
    let foreign: Vec<String> = hashes(instance, Kind::Mod)?.into_iter().filter(|(_, file)| !state.mods.contains_key(file)).map(|(hash, _)| hash).collect();
    let mut known = ask(api, "version_files", &foreign, json!({})).await?;
    all.extend(foreign.iter().filter_map(|hash| known.remove(hash)).map(|version| (version.project_id, Some(version.id))));
    // Selbst gebaute kennt Modrinth nicht, die sollen bleiben
    for (id, project) in [IRIS, SODIUM] {
        if !all.contains_key(project) && mods::ids(instance)?.iter().any(|m| m.1 == id) {
            all.insert(project.into(), None);
        }
    }
    Ok(all)
}

async fn outdated(instance: &Instance, api: &str, minecraft: &str, kind: Kind) -> Result<Vec<(String, Version)>> {
    let files = hashes(instance, kind)?;
    let all: Vec<String> = files.keys().cloned().collect();
    let known = ask(api, "version_files", &all, json!({})).await?;
    let filter = |kinds: &[&str]| json!({"loaders": [kind.loader(minecraft)], "game_versions": [minecraft], "version_types": kinds});
    let mut found = ask(api, "version_files/update", &all, filter(&["release"])).await?;
    // Betas nur, wo schon eine liegt oder es sonst nichts Passendes gibt
    let early = known.iter().filter(|(hash, now)| now.version_type != "release" || !now.fits(minecraft) && !found.contains_key(*hash));
    let early: Vec<String> = early.map(|(hash, _)| hash.clone()).collect();
    found.extend(ask(api, "version_files/update", &early, filter(&["release", "beta", "alpha"])).await?);
    // Sodium kommt nur zusammen mit Iris
    let iris = known.values().any(|now| now.project_id == IRIS.1);
    let mut newer = Vec::new();
    for (hash, version) in found {
        let (Some(now), Some(file)) = (known.get(&hash), files.get(&hash)) else { continue };
        let apart = version.project_id == FABRIC_API || iris && version.project_id == SODIUM.1;
        if apart || version.id == now.id || now.fits(minecraft) && version.date_published <= now.date_published {
            continue;
        }
        let version = if kind == Kind::Shader { edition(api, minecraft, now, version).await? } else { Some(version) };
        newer.extend(version.map(|version| (file.clone(), version)));
    }
    Ok(newer)
}

// Manche Shader gibt es je Version mehrfach, etwa als Lite und Extreme. Dann zählt nur dieselbe Ausgabe
async fn edition(api: &str, minecraft: &str, now: &Version, next: Version) -> Result<Option<Version>> {
    if next.version_number == now.version_number && now.fits(minecraft) {
        return Ok(None);
    }
    let mut all = versions(api, minecraft, Kind::Shader, &next.project_id).await?;
    all.retain(|version| version.version_number == next.version_number);
    if all.len() < 2 {
        return Ok(Some(next));
    }
    let letters = |version: &Version| -> Option<String> {
        Some(version.main(Kind::Shader).ok()?.filename.chars().filter(|c| c.is_alphabetic()).collect())
    };
    Ok(all.into_iter().find(|version| letters(version) == letters(now)))
}

fn hashes(instance: &Instance, kind: Kind) -> Result<BTreeMap<String, String>> {
    let mut all = BTreeMap::new();
    if kind == Kind::Shader {
        for pack in shaders::list(instance)?.packs {
            let path = shaders::place(instance, &pack.file)?;
            if path.is_file() {
                all.insert(net::sha512(&path)?, pack.file);
            }
        }
        return Ok(all);
    }
    for m in mods::list(instance)?.into_iter().filter(|m| !m.fixed) {
        let (active, off) = places(instance, &m.file)?;
        all.insert(net::sha512(if m.enabled { &active } else { &off })?, m.file);
    }
    Ok(all)
}

async fn ask(api: &str, path: &str, hashes: &[String], mut body: Value) -> Result<BTreeMap<String, Version>> {
    if hashes.is_empty() {
        return Ok(BTreeMap::new());
    }
    body["hashes"] = json!(hashes);
    body["algorithm"] = json!("sha512");
    Ok(net::client().post(format!("{api}/{path}")).json(&body).send().await?.error_for_status()?.json().await?)
}

// Liegt dort schon etwas anderes?
fn taken(instance: &Instance, kind: Kind, file: &str, sha512: &str) -> Result<bool> {
    let same = |spot: &PathBuf| net::sha512(spot).is_ok_and(|hash| hash.eq_ignore_ascii_case(sha512));
    Ok(kind.spots(instance, file)?.iter().any(|spot| spot.exists() && !same(spot)))
}

async fn place(instance: &Instance, api: &str, kind: Kind, version: &Version, old: Option<&str>) -> Result<String> {
    let file = version.main(kind)?;
    let project = &version.project_id;
    let mut state = instance.state();
    let mut name = safe(&file.filename);
    let ours = state.of(kind).iter().any(|(file, source)| file.eq_ignore_ascii_case(&name) && source.project == *project);
    // Gleicher Dateiname, aber vielleicht ein anderes Projekt
    if fixed(instance, &name) || !ours && old != Some(name.as_str()) && taken(instance, kind, &name, &file.hashes.sha512)? {
        name = format!("{project}-{name}");
    }
    let mut source = Source { project: project.clone(), version: version.id.clone(), title: None, number: None, icon: None };
    if kind == Kind::Shader {
        let known = state.shaders.values().find(|known| known.project == *project).cloned();
        let known = known.map_or((None, None), |known| (known.title, known.icon));
        (source.title, source.icon) = about(api, project).await.map_or(known, |about| (Some(about.title), about.icon_url));
        source.number = Some(version.version_number.clone());
    }
    let mut spots = kind.spots(instance, &name)?;
    let was_off = match old {
        Some(old) => kind.spots(instance, old)?.get(1).is_some_and(|off| off.exists()),
        None => false,
    };
    let target = spots.swap_remove(usize::from(was_off));
    fs::create_dir_all(target.parent().expect("folder"))?;
    net::download(&file.url, &file.hashes.sha512, file.size, &target, &mut |_| {}).await?;
    for other in spots {
        gone(fs::remove_file(other))?;
    }
    let stale: Vec<String> = match old {
        Some(old) => vec![old.to_owned()],
        None => state.of(kind).iter().filter(|(_, source)| source.project == *project).map(|(file, _)| file.clone()).collect(),
    };
    for stale in stale.iter().filter(|stale| **stale != name) {
        if kind == Kind::Shader {
            shaders::follow(instance, stale, &name)?;
        }
        // Unter Windows ist ein nur anders geschriebener Name dieselbe Datei
        if !(cfg!(windows) && stale.eq_ignore_ascii_case(&name)) {
            for spot in kind.spots(instance, stale)? {
                gone(fs::remove_file(spot))?;
            }
        }
        state.of(kind).remove(stale);
    }
    state.of(kind).insert(name.clone(), source);
    instance.keep(&state)?;
    if kind == Kind::Mod {
        keep_only(instance, &name)?;
    }
    Ok(name)
}

async fn about(api: &str, project: &str) -> Result<Project> {
    Ok(net::client().get(format!("{api}/project/{project}")).send().await?.error_for_status()?.json().await?)
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha512};

    use super::*;
    use crate::{
        instance::State,
        mods::tests::jar,
        shaders::tests::pack,
        testing::{Folder, serve},
    };

    fn version(base: &str, project: &str, number: &str, kind: &str, needs: &[&str]) -> Value {
        entry(base, project, number, kind, needs, ("jar", &jar(project, number)))
    }

    fn entry(base: &str, project: &str, number: &str, kind: &str, needs: &[&str], (ending, data): (&str, &[u8])) -> Value {
        let file = format!("{project}-{number}.{ending}");
        json!({
            "id": format!("{project}-{number}"), "project_id": project, "version_number": number, "version_type": kind,
            "date_published": format!("2026-12-0{number}T00:00:00Z"), "game_versions": ["26.4"],
            "files": [{"url": format!("{base}/file/{file}"), "filename": file, "primary": true,
                "size": data.len(), "hashes": {"sha512": net::hex(&Sha512::digest(data))}}],
            "dependencies": needs.iter().map(|n| json!({"project_id": n, "dependency_type": "required"})).collect::<Vec<_>>(),
        })
    }

    #[tokio::test]
    async fn installs_with_libraries_and_updates() {
        let files = ["map-1", "map-2", "lib-1", "new-1"].map(|n| {
            let (id, number) = n.split_once('-').unwrap();
            (&*Box::leak(format!("/file/{n}.jar").into_boxed_str()), jar(id, number))
        });
        let store = serve(files.to_vec()).await;
        let text = |value: Value| value.to_string().into_bytes();
        let one = version(&store, "map", "1", "release", &["lib", FABRIC_API]);
        let two = version(&store, "map", "2", "release", &["lib", "new"]);
        let hash = |version: &Value| version["files"][0]["hashes"]["sha512"].as_str().unwrap().to_owned();
        let (first, second) = (hash(&one), hash(&two));
        let api = serve(vec![
            ("/project/map/version", text(json!([version(&store, "map", "2", "beta", &[]), one.clone()]))),
            ("/project/new/version", text(json!([version(&store, "new", "1", "release", &[])]))),
            ("/project/lib/version", text(json!([version(&store, "lib", "1", "beta", &["map"])]))),
            ("/project/lost/version", text(json!([version(&store, "map", "1", "release", &["nothing"])]))),
            ("/project/nothing/version", text(json!([]))),
            ("/version_files/update", text(json!({ first.clone(): two.clone(), second.clone(): one.clone() }))),
            ("/version_files", text(json!({ first: one, second: two }))),
        ])
        .await;
        let folder = Folder::new();
        let instance = Instance { root: folder.join("paperclient") };
        assert_eq!(install(&instance, &api, "26.4", Kind::Mod, "lost").await.unwrap_err().code, "no_version");
        assert!(mods::list(&instance).unwrap().is_empty());
        assert_eq!(install(&instance, &api, "26.4", Kind::Mod, "map").await.unwrap(), 2);
        let names = |all: Vec<mods::Mod>| all.into_iter().map(|m| m.file).collect::<Vec<_>>();
        assert_eq!(names(mods::list(&instance).unwrap()), ["lib-1.jar", "map-1.jar"]);
        mods::toggle(&instance, "map-1.jar", false).unwrap();
        assert_eq!(updates(&instance, &api, "26.4", Kind::Mod).await.unwrap(), BTreeMap::from([("map-1.jar".to_owned(), "2".to_owned())]));
        assert_eq!(upgrade(&instance, &api, "26.4", Kind::Mod).await.unwrap(), 1);
        let all = mods::list(&instance).unwrap();
        assert_eq!(all.iter().map(|m| (m.file.as_str(), m.enabled)).collect::<Vec<_>>(), [("lib-1.jar", true), ("map-2.jar", false), ("new-1.jar", true)]);
        assert_eq!(instance.state().mods.len(), 3);
        // Die gemerkte Antwort bietet jetzt die ältere an, die darf nicht kommen
        assert!(updates(&instance, &api, "26.4", Kind::Mod).await.unwrap().is_empty());
        fs::write(instance.mods().join("lib-1.jar"), jar("own", "1")).unwrap();
        instance.keep(&State::default()).unwrap();
        assert_eq!(install(&instance, &api, "26.4", Kind::Mod, "lib").await.unwrap(), 1);
        let names: Vec<_> = mods::list(&instance).unwrap().into_iter().map(|m| (m.file, m.id)).collect();
        assert!(names.contains(&("lib-lib-1.jar".into(), "lib".into())) && names.contains(&("lib-1.jar".into(), "own".into())), "{names:?}");
        for file in ["lib-1.jar", "lib-lib-1.jar"] {
            fs::remove_file(instance.mods().join(file)).unwrap();
        }
        assert!(instance.state().mods.is_empty());
        assert_eq!(install(&instance, &api, "26.4", Kind::Mod, "lib").await.unwrap(), 1);
    }

    #[tokio::test]
    async fn refuses_a_changed_file() {
        let store = serve(vec![("/file/map-1.jar", jar("evil", "1"))]).await;
        let api = serve(vec![("/project/map/version", json!([version(&store, "map", "1", "release", &[])]).to_string().into_bytes())]).await;
        let folder = Folder::new();
        let instance = Instance { root: folder.join("paperclient") };
        assert_eq!(install(&instance, &api, "26.4", Kind::Mod, "map").await.unwrap_err().code, "hash");
        assert_eq!(fs::read_dir(instance.mods()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_shader_brings_its_loader() {
        let (iris, one, two) = (jar("iris", "1"), pack(&["shaders/1"]), pack(&["shaders/2"]));
        let store = serve(vec![("/file/YL57xq9U-1.jar", iris.clone()), ("/file/neo-1.zip", one.clone()), ("/file/neo-2.zip", two.clone())]).await;
        let text = |value: Value| value.to_string().into_bytes();
        let hash = |data: &[u8]| net::hex(&Sha512::digest(data));
        let (first, second) = (entry(&store, "neo", "1", "release", &["other"], ("zip", &one)), entry(&store, "neo", "2", "release", &[], ("zip", &two)));
        let api = serve(vec![
            ("/project/neo/version", text(json!([first]))),
            ("/project/neo", text(json!({"title": "Neo", "icon_url": "https://cdn.modrinth.com/neo.webp"}))),
            ("/project/YL57xq9U/version", text(json!([entry(&store, "YL57xq9U", "1", "release", &["AANobbMI"], ("jar", &iris))]))),
            ("/version_files/update", text(json!({ hash(&one): second }))),
            ("/version_files", text(json!({ hash(&one): first }))),
        ])
        .await;
        let folder = Folder::new();
        let instance = Instance { root: folder.join("paperclient") };
        // Ohne Sodium lässt sich nichts vorbereiten, dann bleibt auch kein halber Rest
        assert_eq!(install(&instance, &api, "26.4", Kind::Shader, "neo").await.unwrap_err().code, "server");
        assert!(!instance.shaders().exists() && !instance.mods().exists());
        fs::create_dir_all(instance.mods()).unwrap();
        fs::write(instance.mods().join("own.jar.disabled"), jar("sodium", "1")).unwrap();
        assert_eq!(install(&instance, &api, "26.4", Kind::Shader, "neo").await.unwrap(), 2);
        assert!(instance.mods().join("own.jar").exists());
        let look = || {
            let all = shaders::list(&instance).unwrap();
            assert_eq!((all.loader, all.packs.len()), ("ready", 1));
            all.packs.into_iter().next().unwrap()
        };
        let now = look();
        assert_eq!((now.file.as_str(), now.name.as_str(), now.version.as_deref(), now.enabled), ("neo-1.zip", "Neo", Some("1"), true));
        assert_eq!(now.icon.unwrap(), "https://cdn.modrinth.com/neo.webp");
        assert_eq!(fs::read_to_string(instance.root.join("config/iris.properties")).unwrap(), "enableShaders=true\nshaderPack=neo-1.zip\n");

        // Auch ein von Hand abgelegtes Pack bekommt Updates, ein Ordner nicht
        instance.keep(&State::default()).unwrap();
        assert_eq!(look().name, "neo-1");
        fs::create_dir_all(instance.shaders().join("folder/shaders")).unwrap();
        assert_eq!(updates(&instance, &api, "26.4", Kind::Shader).await.unwrap(), BTreeMap::from([("neo-1.zip".to_owned(), "2".to_owned())]));
        fs::remove_dir_all(instance.shaders().join("folder")).unwrap();
        fs::write(instance.shaders().join("neo-1.zip.txt"), "SHADOWS=2").unwrap();
        assert_eq!(upgrade(&instance, &api, "26.4", Kind::Shader).await.unwrap(), 1);
        let now = look();
        assert_eq!((now.file.as_str(), now.name.as_str(), now.version.as_deref(), now.enabled), ("neo-2.zip", "Neo", Some("2"), true));
        assert_eq!(fs::read_to_string(instance.shaders().join("neo-2.zip.txt")).unwrap(), "SHADOWS=2");

        // Ein eigenes Pack mit demselben Namen bleibt liegen
        fs::write(instance.shaders().join("neo-1.zip"), pack(&["shaders/mine"])).unwrap();
        fs::write(instance.shaders().join("neo-2.zip.txt"), "SHADOWS=3").unwrap();
        assert_eq!(install(&instance, &api, "26.4", Kind::Shader, "neo").await.unwrap(), 1);
        assert_eq!(fs::read(instance.shaders().join("neo-1.zip")).unwrap(), pack(&["shaders/mine"]));
        assert_eq!(shaders::list(&instance).unwrap().packs.into_iter().find(|pack| pack.enabled).unwrap().file, "neo-neo-1.zip");
    }

    // Iris 1 braucht Sodium 1, Iris 2 braucht Sodium 2, das neueste ist immer 3
    async fn pairs(broken: &'static str) -> (String, impl Fn(&str, &str) -> Vec<u8>) {
        let file = |id: &str, number: &str| jar(id, number);
        let all: Vec<_> = ["1", "2", "3"].into_iter().flat_map(|n| [(SODIUM, n), (IRIS, n)]).collect();
        let files = all.iter().map(|((id, project), n)| {
            let path = format!("/file/{project}-{n}.jar");
            let data = if path.ends_with(broken) { b"broken".to_vec() } else { file(id, n) };
            (&*Box::leak(path.into_boxed_str()), data)
        });
        let mut files: Vec<(&'static str, Vec<u8>)> = files.collect();
        files.push(("/file/neo-1.zip", pack(&["shaders/1"])));
        let store = serve(files).await;
        let text = |value: Value| value.to_string().into_bytes();
        let iris = |n: &str| {
            let mut version = version(&store, IRIS.1, n, "release", &[SODIUM.1]);
            version["dependencies"][0]["version_id"] = json!(format!("{}-{n}", SODIUM.1));
            version["files"][0]["hashes"]["sha512"] = json!(net::hex(&Sha512::digest(file(IRIS.0, n))));
            version["files"][0]["size"] = json!(file(IRIS.0, n).len());
            version
        };
        let sodium = |n: &str| {
            let mut version = version(&store, SODIUM.1, n, "release", &[]);
            version["files"][0]["hashes"]["sha512"] = json!(net::hex(&Sha512::digest(file(SODIUM.0, n))));
            version["files"][0]["size"] = json!(file(SODIUM.0, n).len());
            version
        };
        let hash = |version: &Value| version["files"][0]["hashes"]["sha512"].as_str().unwrap().to_owned();
        let known = json!({ hash(&iris("1")): iris("1"), hash(&iris("2")): iris("2"), hash(&sodium("1")): sodium("1"), hash(&sodium("2")): sodium("2"), hash(&sodium("3")): sodium("3") });
        let newer = json!({ hash(&iris("1")): iris("2"), hash(&sodium("1")): sodium("3"), hash(&sodium("2")): sodium("3") });
        let mut answers = vec![
            ("/project/YL57xq9U/version", text(json!([iris("2"), iris("1")]))),
            ("/project/AANobbMI/version", text(json!([sodium("3"), sodium("2"), sodium("1")]))),
            ("/project/neo/version", text(json!([entry(&store, "neo", "1", "release", &[], ("zip", &pack(&["shaders/1"])))]))),
            ("/version_files/update", text(newer)),
            ("/version_files", text(known)),
        ];
        for n in ["1", "2", "3"] {
            answers.push((Box::leak(format!("/version/{}-{n}", IRIS.1).into_boxed_str()), text(iris(n))));
            answers.push((Box::leak(format!("/version/{}-{n}", SODIUM.1).into_boxed_str()), text(sodium(n))));
        }
        (serve(answers).await, file)
    }

    fn look(instance: &Instance) -> Vec<(String, String, bool)> {
        mods::list(instance).unwrap().into_iter().map(|m| (m.id, m.version, m.enabled)).collect()
    }

    fn both(iris: (&str, bool), sodium: (&str, bool)) -> Vec<(String, String, bool)> {
        [(IRIS.0, iris), (SODIUM.0, sodium)].map(|(id, (version, on))| (id.into(), version.into(), on)).into()
    }

    #[tokio::test]
    async fn iris_and_sodium_always_fit() {
        let (api, file) = pairs("nothing").await;
        let (api, file) = (&api, &file);
        let fresh = |folder: &Folder| {
            let instance = Instance { root: folder.join("paperclient") };
            fs::create_dir_all(instance.mods()).unwrap();
            instance
        };
        // Nicht das neueste Sodium, sondern das von Iris
        let folder = Folder::new();
        let instance = fresh(&folder);
        assert_eq!(install(&instance, api, "26.4", Kind::Shader, "neo").await.unwrap(), 3);
        assert_eq!(look(&instance), both(("2", true), ("2", true)));
        assert!(updates(&instance, api, "26.4", Kind::Mod).await.unwrap().is_empty());
        mods::remove(&instance, "AANobbMI-2.jar").unwrap();
        assert_eq!(install(&instance, api, "26.4", Kind::Mod, SODIUM.1).await.unwrap(), 1);
        assert_eq!(look(&instance), both(("2", true), ("2", true)));

        // Von Hand abgelegt und ausgeschaltet, passt aber nicht dazu
        for (iris, sodium, count) in [(None, "3", 2), (Some("1"), "3", 2), (Some("2"), "1", 1), (Some("1"), "1", 0)] {
            let folder = Folder::new();
            let instance = fresh(&folder);
            fs::write(instance.mods().join("s.jar.disabled"), file(SODIUM.0, sodium)).unwrap();
            if let Some(iris) = iris {
                fs::write(instance.mods().join("i.jar"), file(IRIS.0, iris)).unwrap();
            }
            assert_eq!(loader(&instance, api, "26.4").await.unwrap().len(), count, "{iris:?} {sodium}");
            shaders::start(&instance, api, "26.4").await.unwrap();
            let wanted = if count == 0 { "1" } else { "2" };
            assert_eq!(look(&instance), both((wanted, true), (wanted, true)), "{iris:?} {sodium}");
        }

        // Selbst gebaut bleibt
        let folder = Folder::new();
        let instance = fresh(&folder);
        fs::write(instance.mods().join("i.jar"), file(IRIS.0, "9")).unwrap();
        shaders::start(&instance, api, "26.4").await.unwrap();
        assert_eq!(look(&instance), both(("9", true), ("3", true)));

        // Ein Update nimmt Sodium mit, aus bleibt aus
        for on in [true, false] {
            let folder = Folder::new();
            let instance = fresh(&folder);
            for (name, id) in [("i.jar", IRIS.0), ("s.jar", SODIUM.0)] {
                fs::write(instance.mods().join(name), file(id, "1")).unwrap();
            }
            mods::toggle(&instance, "i.jar", on).unwrap();
            assert_eq!(updates(&instance, api, "26.4", Kind::Mod).await.unwrap(), BTreeMap::from([("i.jar".to_owned(), "2".to_owned())]));
            assert_eq!(upgrade(&instance, api, "26.4", Kind::Mod).await.unwrap(), 1);
            assert_eq!(look(&instance), both(("2", on), ("2", true)));
        }

        // Nach dem Wechsel auf ein neues Minecraft gilt das alte Paar nicht mehr
        assert!(loader(&instance, api, "26.4").await.unwrap().is_empty());
        assert!(!matched(api, "26.5", &Some("YL57xq9U-2".into()), &Some("AANobbMI-2".into())).await);
    }

    #[tokio::test]
    async fn a_broken_download_never_stops_the_game() {
        for (broken, left) in [("YL57xq9U-2.jar", vec![("sodium", "2", true)]), ("AANobbMI-2.jar", Vec::new())] {
            let (api, file) = pairs(broken).await;
            let folder = Folder::new();
            let instance = Instance { root: folder.join("paperclient") };
            assert!(install(&instance, &api, "26.4", Kind::Shader, "neo").await.is_err());
            let left: Vec<(String, String, bool)> = left.into_iter().map(|(id, version, on)| (id.into(), version.into(), on)).collect();
            assert_eq!(look(&instance), left);
            assert!(!instance.shaders().exists());

            let folder = Folder::new();
            let instance = Instance { root: folder.join("paperclient") };
            fs::create_dir_all(instance.mods()).unwrap();
            for (name, id) in [("i.jar", IRIS.0), ("s.jar", SODIUM.0)] {
                fs::write(instance.mods().join(name), file(id, "1")).unwrap();
            }
            assert!(upgrade(&instance, &api, "26.4", Kind::Mod).await.is_err());
            assert!(look(&instance).iter().all(|(id, _, on)| id == SODIUM.0 || !on));
        }
    }

    #[tokio::test]
    async fn keeps_the_chosen_edition() {
        let data = |name: &str| pack(&[&format!("shaders/{name}")]);
        let names = ["lite-1", "extreme-1", "lite-2", "extreme-2"];
        let files = names.map(|name| (&*Box::leak(format!("/file/{name}.zip").into_boxed_str()), data(name)));
        let store = serve(files.to_vec()).await;
        let make = |name: &str| {
            let (kind, number) = name.split_once('-').unwrap();
            let mut version = entry(&store, kind, number, "release", &[], ("zip", &data(name)));
            version["project_id"] = json!("vibrant");
            version
        };
        let hash = |name: &str| net::hex(&Sha512::digest(data(name)));
        let text = |value: Value| value.to_string().into_bytes();
        let api = |newest: &'static str| {
            let update: serde_json::Map<_, _> = names.iter().map(|name| (hash(name), make(newest))).collect();
            let known: serde_json::Map<_, _> = names.iter().map(|name| (hash(name), make(name))).collect();
            serve(vec![
                ("/project/vibrant/version", text(json!(names.map(&make)))),
                ("/version_files/update", text(json!(update))),
                ("/version_files", text(json!(known))),
            ])
        };
        let folder = Folder::new();
        let instance = Instance { root: folder.join("paperclient") };
        fs::create_dir_all(instance.shaders()).unwrap();
        for name in ["lite-1", "extreme-1"] {
            fs::write(instance.shaders().join(format!("{name}.zip")), data(name)).unwrap();
        }
        let packs = || shaders::list(&instance).unwrap().packs.into_iter().map(|pack| pack.file).collect::<Vec<_>>();
        assert!(updates(&instance, &api("extreme-1").await, "26.4", Kind::Shader).await.unwrap().is_empty());
        let next = api("extreme-2").await;
        assert_eq!(upgrade(&instance, &next, "26.4", Kind::Shader).await.unwrap(), 2);
        assert_eq!(packs(), ["extreme-2.zip", "lite-2.zip"]);
    }

    #[tokio::test]
    async fn neolux_comes_first_and_only_once() {
        let hit = |id: &str| json!({"project_id": id, "slug": id, "title": id, "description": "", "author": "", "downloads": 1, "icon_url": null});
        let page = json!({"hits": [hit("a"), hit(NEOLUX), hit("b")], "total_hits": 45}).to_string().into_bytes();
        let own = json!({"hits": [hit(NEOLUX)], "total_hits": 1}).to_string().into_bytes();
        let special = "/search?query=&facets=%5B%5B%22project_id";
        let folder = Folder::new();
        let instance = Instance { root: folder.join("paperclient") };
        let api = serve(vec![(special, own), ("/search", page.clone())]).await;
        let broken = serve(vec![(special, Vec::new()), ("/search", page)]).await;
        for (api, query, offset, wanted, more) in [
            (&api, "", 0, &[NEOLUX, "a", "b"][..], true),
            (&api, "", 20, &["a", "b"], true),
            (&api, "", 40, &["a", "b"], false),
            (&api, "neo", 0, &["a", NEOLUX, "b"], true),
            (&broken, "", 0, &["a", NEOLUX, "b"], true),
        ] {
            let page = search(&instance, api, "26.4", Kind::Shader, query, offset).await.unwrap();
            assert_eq!((page.hits.iter().map(|hit| hit.project_id.as_str()).collect::<Vec<_>>().as_slice(), page.more), (wanted, more));
        }
    }
}
