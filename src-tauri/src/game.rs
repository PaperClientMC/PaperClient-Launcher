use std::{
    collections::{BTreeSet, HashMap},
    env, fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
};

use futures_util::{
    FutureExt, StreamExt, TryStreamExt,
    future::{BoxFuture, try_join},
    stream,
};
use serde_json::Value;

use crate::{
    error::{Problem, Result},
    manifest::{Manifest, plain},
    net,
    profile::replace,
};

pub const LIST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub const OBJECTS: &str = "https://resources.download.minecraft.net";
const LIMIT: usize = 8 << 20;
const BIG: u64 = 1 << 20;

struct Need {
    path: String,
    url: String,
    sha1: String,
    size: u64,
}

// Alles, was der Minecraft Launcher sonst selbst und viel langsamer lädt. Nur Java bleibt bei ihm
pub struct Game {
    pub id: String,
    texts: Vec<(String, Vec<u8>)>,
    needs: Vec<Need>,
}

impl Game {
    pub async fn load(data: &Path, manifest: &Manifest, list: &str, objects: &str) -> Result<Self> {
        let minecraft = &manifest.minecraft;
        if !plain(minecraft) {
            return Err(odd());
        }
        let place = format!("versions/{minecraft}/{minecraft}.json");
        let local = fs::read(data.join(&place)).ok().filter(|text| parse(text).is_ok_and(|v| v["assetIndex"]["id"].is_string()));
        let text = match local {
            Some(text) => text,
            None => {
                let all = parse(&net::bytes(list, LIMIT).await?)?;
                let entry = all["versions"].as_array().and_then(|all| all.iter().find(|v| v["id"] == minecraft.as_str())).ok_or_else(odd)?;
                checked(entry).await?
            }
        };
        let version = parse(&text)?;
        let assets = &version["assetIndex"];
        let name = assets["id"].as_str().filter(|id| plain(id)).ok_or_else(odd)?;
        let index_place = format!("assets/indexes/{name}.json");
        let sha1 = assets["sha1"].as_str().unwrap_or_default();
        let index = match fs::read(data.join(&index_place)) {
            Ok(index) if net::matches(&index, sha1) => index,
            _ => checked(assets).await?,
        };

        let id = manifest.id();
        let mut needs = Vec::new();
        needs.extend(need(&version["downloads"]["client"], format!("versions/{id}/{id}.jar")));
        let log = &version["logging"]["client"]["file"];
        needs.extend(log["id"].as_str().and_then(|id| need(log, format!("assets/log_configs/{id}"))));
        for library in version["libraries"].as_array().into_iter().flatten().filter(|library| allowed(&library["rules"])) {
            let file = &library["downloads"]["artifact"];
            needs.extend(file["path"].as_str().and_then(|path| need(file, format!("libraries/{path}"))));
        }
        for library in manifest.profile.get("libraries").and_then(Value::as_array).into_iter().flatten() {
            needs.extend(maven(library));
        }
        let mut seen = BTreeSet::new();
        for object in parse(&index)?["objects"].as_object().into_iter().flat_map(|all| all.values()) {
            let (Some(hash), Some(size)) = (object["hash"].as_str(), object["size"].as_u64()) else { continue };
            if hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && seen.insert(hash.to_owned()) {
                let short = format!("{}/{hash}", &hash[..2]);
                needs.push(Need { path: format!("assets/objects/{short}"), url: format!("{objects}/{short}"), sha1: hash.into(), size });
            }
        }
        Ok(Self { id: id.into(), texts: vec![(place, text), (index_place, index)], needs })
    }

    pub fn bytes(&self, data: &Path) -> u64 {
        self.missing(data).iter().map(|need| need.size).sum()
    }

    // Ordner lesen statt jede Datei einzeln fragen, das ist unter Windows viel schneller
    fn missing(&self, data: &Path) -> Vec<&Need> {
        let there: HashMap<String, u64> = objects(data).filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.metadata().ok()?.len()))).collect();
        let size = |need: &Need| match need.path.strip_prefix("assets/objects/") {
            Some(_) => there.get(&need.sha1).copied(),
            None => data.join(&need.path).metadata().ok().map(|meta| meta.len()),
        };
        self.needs.iter().filter(|need| size(need) != Some(need.size)).collect()
    }

    // Klappt etwas nicht, holt es der Minecraft Launcher nach. Nur eine volle Platte hält den Start auf
    pub async fn fetch(&self, data: &Path, others: &[PathBuf], step: &mut (impl FnMut(u64) + Send)) -> Result<()> {
        sweep(data);
        let needs = self.missing(data);
        let folders: BTreeSet<_> = needs.iter().filter_map(|need| Some(data.join(&need.path).parent()?.to_path_buf())).collect();
        for folder in folders {
            fs::create_dir_all(folder)?;
        }
        for (path, text) in &self.texts {
            let target = data.join(path);
            if fs::read(&target).ok().as_ref() != Some(text) {
                fs::create_dir_all(target.parent().expect("folder"))?;
                replace(&target, text)?;
            }
        }
        let work = Work { data, others, step: Mutex::new(step), failed: AtomicU32::new(0) };
        let (mut big, mut small) = (Vec::new(), Vec::new());
        for need in needs {
            let job: BoxFuture<'_, Result<()>> = work.get(need).boxed();
            if need.size >= BIG { big.push(job) } else { small.push(job) }
        }
        let big = stream::iter(big).buffer_unordered(8).try_collect::<()>();
        let small = stream::iter(small).buffer_unordered(40).try_collect::<()>();
        let result = try_join(big, small).await;
        if result.is_err() {
            sweep(data);
        }
        result.map(|_| ())
    }
}

struct Work<'a, F> {
    data: &'a Path,
    others: &'a [PathBuf],
    step: Mutex<&'a mut F>,
    failed: AtomicU32,
}

impl<F: FnMut(u64) + Send> Work<'_, F> {
    async fn get(&self, need: &Need) -> Result<()> {
        if self.failed.load(Relaxed) >= 5 {
            return Ok(());
        }
        let target = self.data.join(&need.path);
        let result = match self.copy(need, &target).await {
            Ok(true) => Ok(()),
            Err(problem) if problem.code == "full" => Err(problem),
            _ => net::download(&need.url, &need.sha1, need.size, &target, &mut |more| self.count(more)).await,
        };
        match result {
            Err(problem) if problem.code == "full" => Err(problem),
            Err(_) => {
                self.failed.fetch_add(1, Relaxed);
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    // Was ein anderer Launcher schon hat, muss nicht nochmal durchs Netz
    async fn copy(&self, need: &Need, target: &Path) -> Result<bool> {
        for other in self.others {
            let source = other.join(&need.path);
            if !source.metadata().is_ok_and(|meta| meta.is_file() && meta.len() == need.size) {
                continue;
            }
            let Ok(content) = tokio::fs::read(&source).await else { continue };
            if net::matches(&content, &need.sha1) {
                let part = target.with_added_extension("part");
                tokio::fs::write(&part, content).await?;
                tokio::fs::rename(&part, target).await?;
                self.count(need.size);
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn count(&self, more: u64) {
        (self.step.lock().unwrap())(more);
    }
}

pub fn others(data: &Path) -> Vec<PathBuf> {
    let (root, places): (_, &[&str]) = if cfg!(windows) {
        ("APPDATA", &["PrismLauncher", "ModrinthApp/meta"])
    } else {
        (
            "HOME",
            &[
                ".minecraft",
                ".var/app/com.mojang.Minecraft/.minecraft",
                ".local/share/PrismLauncher",
                ".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher",
                ".local/share/ModrinthApp/meta",
                ".var/app/com.modrinth.ModrinthApp/data/ModrinthApp/meta",
            ],
        )
    };
    let Some(root) = env::var_os(root).map(PathBuf::from) else { return Vec::new() };
    places.iter().map(|place| root.join(place)).filter(|place| place != data && place.is_dir()).collect()
}

fn objects(data: &Path) -> impl Iterator<Item = fs::DirEntry> + use<> {
    let folders = fs::read_dir(data.join("assets/objects")).into_iter().flatten().flatten();
    folders.filter_map(|folder| fs::read_dir(folder.path()).ok()).flatten().flatten()
}

// Reste von einem abgebrochenen Download
fn sweep(data: &Path) {
    for entry in objects(data).filter(|entry| entry.path().extension().is_some_and(|end| end == "part")) {
        let _ = fs::remove_file(entry.path());
    }
}

fn odd() -> Problem {
    Problem::new("server", "unexpected answer")
}

fn parse(text: &[u8]) -> Result<Value> {
    serde_json::from_slice(text).map_err(|_| odd())
}

async fn checked(entry: &Value) -> Result<Vec<u8>> {
    let (Some(url), Some(sha1)) = (entry["url"].as_str(), entry["sha1"].as_str()) else { return Err(odd()) };
    let text = net::bytes(url, LIMIT).await?;
    if net::matches(&text, sha1) { Ok(text) } else { Err(Problem::new("hash", "wrong checksum")) }
}

fn need(file: &Value, path: String) -> Option<Need> {
    let (url, sha1, size) = (file["url"].as_str()?, file["sha1"].as_str()?, file["size"].as_u64()?);
    let good = path.split('/').all(plain) && sha1.len() == 40 && size < 1 << 30;
    good.then(|| Need { path, url: url.into(), sha1: sha1.into(), size })
}

// Fabric nennt nur den Namen, der Ort ergibt sich daraus. Forge nennt beides
fn maven(library: &Value) -> Option<Need> {
    let file = &library["downloads"]["artifact"];
    if let Some(path) = file["path"].as_str() {
        return need(file, format!("libraries/{path}"));
    }
    let mut name = library["name"].as_str()?.split(':');
    let (group, artifact, version) = (name.next()?.replace('.', "/"), name.next()?, name.next()?);
    if name.next().is_some() {
        return None;
    }
    let path = format!("{group}/{artifact}/{version}/{artifact}-{version}.jar");
    let mut file = library.clone();
    file["url"] = format!("{}/{path}", library["url"].as_str()?.trim_end_matches('/')).into();
    need(&file, format!("libraries/{path}"))
}

fn allowed(rules: &Value) -> bool {
    let Some(rules) = rules.as_array() else { return true };
    let fits = |rule: &&Value| {
        let (system, arch) = (rule["os"]["name"].as_str(), rule["os"]["arch"].as_str());
        system.is_none_or(|name| name == env::consts::OS) && arch.is_none_or(|arch| arch == env::consts::ARCH)
    };
    rules.iter().rfind(fits).is_some_and(|rule| rule["action"] == "allow")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{Folder, serve};

    fn sha1(data: &[u8]) -> String {
        net::sha1(data)
    }

    fn list(base: &str) -> Manifest {
        serde_json::from_value(json!({
            "format": 1, "serial": 1, "version": "1", "minecraft": "26.4", "files": [],
            "profile": {"id": "fabric-loader-1-26.4", "libraries": [
                {"name": "org.ow2.asm:asm:9", "url": format!("{base}/maven/"), "sha1": sha1(b"asm"), "size": 3},
                {"name": "net.fabricmc:fabric-loader:1", "url": format!("{base}/maven/")},
            ]},
        }))
        .unwrap()
    }

    async fn server(broken: bool) -> String {
        let (one, two) = (sha1(b"one"), sha1(b"two!"));
        let index = json!({"objects": {"a": {"hash": one, "size": 3}, "b": {"hash": two, "size": 4}, "c": {"hash": one, "size": 3}}}).to_string();
        // Die eigene Adresse steht erst nach dem Start fest, darum liegen die Dateien auf einem zweiten Server
        let leak = |text: String| -> &'static str { text.leak() };
        let mut answers: Vec<(&'static str, Vec<u8>)> = vec![
            ("/client", b"client".to_vec()),
            ("/lib", b"lib".to_vec()),
            ("/maven/org/ow2/asm/asm/9/asm-9.jar", b"asm".to_vec()),
            ("/index", index.clone().into_bytes()),
            (leak(format!("/{}/{one}", &one[..2])), b"one".to_vec()),
        ];
        if !broken {
            answers.push((leak(format!("/{}/{two}", &two[..2])), b"two!".to_vec()));
        }
        let files = serve(answers).await;
        let library = |path: &str, rules: Value| json!({"rules": rules, "downloads": {"artifact": {"path": path, "url": format!("{files}/lib"), "sha1": sha1(b"lib"), "size": 3}}});
        let version = json!({
            "assetIndex": {"id": "36", "url": format!("{files}/index"), "sha1": sha1(index.as_bytes())},
            "downloads": {"client": {"url": format!("{files}/client"), "sha1": sha1(b"client"), "size": 6}},
            "libraries": [
                library("a/b/1/b-1.jar", Value::Null),
                library("a/own/1/own-1.jar", json!([{"action": "allow", "os": {"name": env::consts::OS}}])),
                library("a/mac/1/mac-1.jar", json!([{"action": "allow", "os": {"name": "osx"}}])),
                library("../../evil.jar", Value::Null),
            ],
        })
        .to_string();
        let versions = serve(vec![("/v", version.clone().into_bytes())]).await;
        let all = json!({"versions": [{"id": "26.4", "url": format!("{versions}/v"), "sha1": sha1(version.as_bytes())}]});
        let list = serve(vec![("/list", all.to_string().into_bytes())]).await;
        format!("{list}/list {files}")
    }

    #[tokio::test]
    async fn loads_copies_and_continues() {
        let both = server(false).await;
        let (versions, files) = both.split_once(' ').unwrap();
        let (folder, other) = (Folder::new(), Folder::new());
        let game = Game::load(&folder, &list(files), versions, files).await.unwrap();
        assert_eq!(game.bytes(&folder), 6 + 3 + 3 + 3 + 3 + 4);
        assert!(fs::read_dir(&*folder).unwrap().next().is_none());

        // Ein Teil liegt schon woanders, ein Rest ist kaputt
        let (one, two) = (sha1(b"one"), sha1(b"two!"));
        let object = |hash: &str| format!("assets/objects/{}/{hash}", &hash[..2]);
        for (place, content) in [(object(&one), "one"), (object(&two), "bad!")] {
            fs::create_dir_all(other.join(&place).parent().unwrap()).unwrap();
            fs::write(other.join(&place), content).unwrap();
        }
        let rest = folder.join(format!("{}.part", object(&one)));
        fs::create_dir_all(rest.parent().unwrap()).unwrap();
        fs::write(&rest, "o").unwrap();
        let mut sum = 0;
        game.fetch(&folder, &[other.to_path_buf()], &mut |more| sum += more).await.unwrap();
        assert_eq!((sum, game.bytes(&folder), rest.exists()), (22, 0, false));
        assert_eq!(fs::read(folder.join(object(&two))).unwrap(), b"two!");
        for place in ["versions/fabric-loader-1-26.4/fabric-loader-1-26.4.jar", "versions/26.4/26.4.json", "assets/indexes/36.json", "libraries/org/ow2/asm/asm/9/asm-9.jar", "libraries/a/own/1/own-1.jar"] {
            assert!(folder.join(place).is_file(), "{place}");
        }
        assert!(!folder.join("libraries/a/mac").exists());

        // Danach geht es ohne Netz, und Fehlendes wird bemerkt
        fs::remove_file(folder.join(object(&one))).unwrap();
        let nobody = "http://127.0.0.1:9";
        assert_eq!(Game::load(&folder, &list(files), nobody, nobody).await.unwrap().bytes(&folder), 3);
    }

    #[tokio::test]
    async fn a_missing_file_never_stops_the_start() {
        let both = server(true).await;
        let (versions, files) = both.split_once(' ').unwrap();
        let folder = Folder::new();
        let game = Game::load(&folder, &list(files), versions, files).await.unwrap();
        game.fetch(&folder, &[], &mut |_| {}).await.unwrap();
        assert_eq!(game.bytes(&folder), 4);
        assert_eq!(objects(&folder).count(), 1);
    }

    // Lädt alles echt von Mojang: LIST=manifest.json TARGET=ordner
    #[tokio::test]
    #[ignore]
    async fn real() {
        let manifest: Manifest = serde_json::from_slice(&fs::read(env::var("LIST").unwrap()).unwrap()).unwrap();
        let folder = PathBuf::from(env::var("TARGET").unwrap());
        fs::create_dir_all(&folder).unwrap();
        let start = std::time::Instant::now();
        let game = Game::load(&folder, &manifest, LIST, OBJECTS).await.unwrap();
        let (total, others) = (game.bytes(&folder), if env::var_os("COPY").is_some() { others(&folder) } else { Vec::new() });
        println!("{} files, {total} bytes, others {}, lists {:?}", game.missing(&folder).len(), others.len(), start.elapsed());
        let mut sum = 0;
        game.fetch(&folder, &others, &mut |more| sum += more).await.unwrap();
        println!("counted {sum}, left {}, {:?}", game.bytes(&folder), start.elapsed());
        assert_eq!(game.bytes(&folder), 0);
    }
}
