use std::{collections::BTreeMap, fs, path::Path};

use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    error::{Problem, Result},
    net,
    profile::replace,
};

const URL: &str = "https://paperclient.paperstream.dev/launcher/manifest.json";
const KEY: &str = include_str!("../manifest.pub");
const LIMIT: usize = 256 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Manifest {
    pub format: u32,
    pub serial: u64,
    pub version: String,
    pub minecraft: String,
    pub profile: Map<String, Value>,
    pub files: Vec<File>,
    #[serde(default)]
    pub notes: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub launcher: Option<Launcher>,
    // Ältere Minecraft-Versionen, die eigene Instanzen noch nehmen können
    #[serde(default)]
    pub others: Vec<Release>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Release {
    pub version: String,
    pub minecraft: String,
    pub profile: Map<String, Value>,
    pub files: Vec<File>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct File {
    pub id: String,
    pub file: String,
    pub url: String,
    pub sha512: String,
    pub size: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Launcher {
    pub version: String,
    pub page: String,
    // Launcher bis 0.1.0-BETA kennen nur die Seite
    #[serde(default)]
    pub builds: BTreeMap<String, Build>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Build {
    pub url: String,
    pub sha512: String,
    pub size: u64,
}

fn hash(text: &str) -> bool {
    text.len() == 128 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Manifest {
    pub fn id(&self) -> &str {
        self.profile.get("id").and_then(Value::as_str).unwrap_or_default()
    }

    pub fn minecrafts(&self) -> Vec<String> {
        [&self.minecraft].into_iter().chain(self.others.iter().map(|other| &other.minecraft)).cloned().collect()
    }

    // Dieselbe Liste aus Sicht einer Instanz, leer heißt die neueste Version
    pub fn narrow(mut self, minecraft: &str) -> Option<Self> {
        if minecraft.is_empty() || minecraft == self.minecraft {
            return Some(self);
        }
        let other = self.others.iter().find(|other| other.minecraft == minecraft)?.clone();
        (self.version, self.minecraft, self.profile, self.files) = (other.version, other.minecraft, other.profile, other.files);
        self.notes.clear();
        Some(self)
    }

    fn check(self) -> Result<Self> {
        let fine = |profile: &Map<String, Value>, files: &[File]| {
            plain(profile.get("id").and_then(Value::as_str).unwrap_or_default())
                && !files.is_empty()
                && files.iter().all(|f| {
                    plain(&f.file) && f.file.ends_with(".jar") && f.url.starts_with("https://") && f.size < 256 << 20 && hash(&f.sha512)
                })
        };
        let good = self.format == 1
            && fine(&self.profile, &self.files)
            && self.others.iter().all(|other| plain(&other.minecraft) && fine(&other.profile, &other.files))
            && self.launcher.as_ref().is_none_or(|l| l.page.starts_with("https://"));
        if good { Ok(self) } else { Err(Problem::new("signature", "unexpected content")) }
    }
}

impl Build {
    // Nur vom eigenen Server, egal was in der Liste steht
    pub fn trusted(&self) -> bool {
        #[cfg(feature = "dev")]
        let test = std::env::var("PAPERCLIENT_LIST").ok().and_then(|url| Some(self.url.starts_with(&url[..=url.rfind('/')?])));
        #[cfg(not(feature = "dev"))]
        let test: Option<bool> = None;
        let own = self.url.strip_prefix("https://").and_then(|rest| rest.strip_prefix(net::HOST)).is_some_and(|rest| rest.starts_with('/'));
        (own || test == Some(true)) && self.size > 0 && self.size < 256 << 20 && hash(&self.sha512)
    }
}

// 1.8.9 läuft mit Forge und Java 8 statt mit Fabric
pub fn legacy(minecraft: &str) -> bool {
    minecraft == "1.8.9"
}

pub fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 200
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name.chars().all(|c| c.is_alphanumeric() || " ._+-()[]!',&@#~=".contains(c))
}

// Der zweite Wert sagt, ob die Liste frisch ist oder noch die gemerkte
pub async fn load(cache: &Path) -> Result<(Manifest, bool)> {
    #[cfg(feature = "dev")]
    if let Some(path) = std::env::var_os("PAPERCLIENT_MANIFEST") {
        let manifest = serde_json::from_slice(&fs::read(path)?).map_err(|error| Problem::new("signature", error))?;
        return Ok((manifest, true));
    }
    #[cfg(feature = "dev")]
    if let (Ok(url), Ok(key)) = (std::env::var("PAPERCLIENT_LIST"), std::env::var("PAPERCLIENT_LIST_KEY")) {
        return load_from(&url, &fs::read_to_string(key)?, cache).await;
    }
    load_from(URL, KEY, cache).await
}

async fn load_from(url: &str, key: &str, cache: &Path) -> Result<(Manifest, bool)> {
    let data = cache.join("manifest.json");
    let sign = cache.join("manifest.json.sig");
    let known = (|| open(key, &fs::read(&data).ok()?, &fs::read(&sign).ok()?).ok())();
    let fresh = async {
        let (bytes, signature) = (net::bytes(url, LIMIT).await?, net::bytes(&format!("{url}.sig"), 4096).await?);
        let manifest = open(key, &bytes, &signature)?;
        // Eine echte, aber alte Liste darf nichts zurückdrehen
        if known.as_ref().is_some_and(|k| k.serial > manifest.serial) {
            return Err(Problem::new("signature", "older than the known one"));
        }
        fs::create_dir_all(cache)?;
        replace(&data, &bytes)?;
        replace(&sign, &signature)?;
        Ok(manifest)
    };
    match fresh.await {
        Ok(manifest) => Ok((manifest, true)),
        Err(problem) => known.map(|manifest| (manifest, false)).ok_or(problem),
    }
}

fn open(key: &str, data: &[u8], signature: &[u8]) -> Result<Manifest> {
    let bad = |detail: &str| Problem::new("signature", detail);
    let text = |data: &[u8]| STANDARD.decode(data.trim_ascii()).ok().and_then(|d| String::from_utf8(d).ok());
    let key = text(key.as_bytes()).and_then(|k| PublicKey::decode(&k).ok()).ok_or_else(|| bad("key"))?;
    let signature = text(signature).and_then(|s| Signature::decode(&s).ok()).ok_or_else(|| bad("signature format"))?;
    key.verify(data, &signature, false).map_err(|_| bad("wrong signature"))?;
    serde_json::from_slice::<Manifest>(data).map_err(|error| Problem::new("signature", error))?.check()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Folder, serve};

    const TEST_KEY: &str = include_str!("../tests/test.pub");
    const OLD: (&[u8], &[u8]) = (include_bytes!("../tests/old.json"), include_bytes!("../tests/old.json.sig"));
    const NEW: (&[u8], &[u8]) = (include_bytes!("../tests/new.json"), include_bytes!("../tests/new.json.sig"));

    fn answers(set: (&[u8], &[u8])) -> Vec<(&'static str, Vec<u8>)> {
        vec![("/m.json.sig", set.1.to_vec()), ("/m.json", set.0.to_vec())]
    }

    #[test]
    fn only_trusts_the_signature() {
        assert_eq!(open(TEST_KEY, NEW.0, NEW.1).unwrap().version, "0.2.0-BETA");
        let mut changed = NEW.0.to_vec();
        let at = changed.iter().position(|b| *b == b'2').unwrap();
        changed[at] = b'3';
        assert_eq!(open(TEST_KEY, &changed, NEW.1).unwrap_err().code, "signature");
        assert_eq!(open(TEST_KEY, NEW.0, OLD.1).unwrap_err().code, "signature");
        assert_eq!(open(KEY, NEW.0, NEW.1).unwrap_err().code, "signature");
        assert_eq!(open(TEST_KEY, NEW.0, b"").unwrap_err().code, "signature");
    }

    #[test]
    fn refuses_odd_content() {
        let good: Value = serde_json::from_slice(NEW.0).unwrap();
        let check = |change: &dyn Fn(&mut Value)| {
            let mut value = good.clone();
            change(&mut value);
            serde_json::from_value::<Manifest>(value).unwrap().check().is_ok()
        };
        assert!(check(&|_| {}));
        assert!(!check(&|v| v["files"][0]["file"] = "../evil.jar".into()));
        assert!(!check(&|v| v["files"][0]["file"] = "a/b.jar".into()));
        assert!(!check(&|v| v["files"][0]["file"] = "c:evil.jar".into()));
        assert!(!check(&|v| v["files"][0]["file"] = "evil.exe".into()));
        assert!(!check(&|v| v["files"][0]["url"] = "http://example.org/a.jar".into()));
        assert!(!check(&|v| v["files"][0]["sha512"] = "".into()));
        assert!(!check(&|v| v["profile"]["id"] = "../x".into()));
        assert!(!check(&|v| v["format"] = 2.into()));
    }

    #[test]
    fn older_versions_and_builds() {
        let mut value: Value = serde_json::from_slice(NEW.0).unwrap();
        let mut other = value.clone();
        other["minecraft"] = "26.3".into();
        other["version"] = "0.1.5-BETA".into();
        value["others"] = serde_json::json!([other]);
        let now = value["minecraft"].as_str().unwrap().to_owned();
        let all = serde_json::from_value::<Manifest>(value.clone()).unwrap().check().unwrap();
        assert_eq!(all.minecrafts(), [now.as_str(), "26.3"]);
        assert_eq!(all.clone().narrow("").unwrap().version, "0.2.0-BETA");
        assert_eq!(all.clone().narrow("26.3").unwrap().version, "0.1.5-BETA");
        assert!(all.narrow("26.2").is_none());
        value["others"][0]["files"][0]["file"] = "../evil.jar".into();
        assert!(serde_json::from_value::<Manifest>(value).unwrap().check().is_err());

        let build = |url: &str| Build { url: url.into(), sha512: "ab".repeat(64), size: 5 };
        assert!(build("https://paperclient.paperstream.dev/launcher/a.exe").trusted());
        for url in [
            "http://paperclient.paperstream.dev/a",
            "https://paperclient.paperstream.dev.evil.org/a",
            "https://paperclient.paperstream.dev@evil.org/a",
            "https://evil.org/paperclient.paperstream.dev/a",
        ] {
            assert!(!build(url).trusted(), "{url}");
        }
        assert!(!Build { size: 0, ..build("https://paperclient.paperstream.dev/a") }.trusted());
        assert!(!Build { size: 256 << 20, ..build("https://paperclient.paperstream.dev/a") }.trusted());
        assert!(!Build { sha512: "ab".into(), ..build("https://paperclient.paperstream.dev/a") }.trusted());
    }

    #[tokio::test]
    async fn remembers_and_never_goes_back() {
        let cache = Folder::new();
        let old = serve(answers(OLD)).await + "/m.json";
        let new = serve(answers(NEW)).await + "/m.json";
        let nobody = "http://127.0.0.1:9/m.json";
        assert_eq!(load_from(nobody, TEST_KEY, &cache).await.unwrap_err().code, "network");
        let version = async |url: &str| load_from(url, TEST_KEY, &cache).await.map(|(manifest, fresh)| (manifest.version, fresh)).unwrap();
        assert_eq!(version(&old).await, ("0.1.0-BETA".into(), true));
        assert_eq!(version(&new).await, ("0.2.0-BETA".into(), true));
        assert_eq!(version(&old).await, ("0.2.0-BETA".into(), false));
        assert_eq!(version(nobody).await, ("0.2.0-BETA".into(), false));
    }
}
