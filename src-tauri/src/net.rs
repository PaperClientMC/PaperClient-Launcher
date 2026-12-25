use std::{path::Path, sync::OnceLock, time::Duration};

use reqwest::{Client, redirect::Policy};
use sha1::Sha1;
use sha2::{Digest, Sha512};
use tokio::{fs, io::AsyncWriteExt, time::sleep};

use crate::error::{Problem, Result};

const AGENT: &str = concat!("PaperClient-Launcher/", env!("CARGO_PKG_VERSION"), " (+https://paperstream.dev)");
pub const HOST: &str = "paperclient.paperstream.dev";
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 1000 });

pub fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        Client::builder()
            .user_agent(AGENT)
            .https_only(!cfg!(any(test, feature = "dev")))
            .redirect(Policy::custom(|next| {
                let ours = next.previous().first().is_some_and(|url| url.host_str() == Some(HOST));
                // Der eigene Server darf nicht woandershin schicken
                if ours && next.url().host_str() != Some(HOST) || next.previous().len() > 5 {
                    next.error("unexpected redirect")
                } else {
                    next.follow()
                }
            }))
            // Über HTTP/2 kappt das CDN von Modrinth etwa jeden zehnten Download
            .http1_only()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(20))
            .build()
            .expect("http client")
    })
}

pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha1(data: &[u8]) -> String {
    hex(&Sha1::digest(data))
}

pub fn matches(data: &[u8], hash: &str) -> bool {
    sha1(data).eq_ignore_ascii_case(hash)
}

// Mojang nennt SHA-1, alle anderen SHA-512
enum Sum {
    Mojang(Sha1),
    Strong(Sha512),
}

impl Sum {
    fn new(expected: &str) -> Self {
        if expected.len() == 40 { Self::Mojang(Sha1::new()) } else { Self::Strong(Sha512::new()) }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            Self::Mojang(hash) => hash.update(data),
            Self::Strong(hash) => hash.update(data),
        }
    }

    fn end(self) -> String {
        match self {
            Self::Mojang(hash) => hex(&hash.finalize()),
            Self::Strong(hash) => hex(&hash.finalize()),
        }
    }
}

pub fn sha512(file: &Path) -> std::io::Result<String> {
    let mut hash = Sha512::new();
    let mut file = std::fs::File::open(file)?;
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = std::io::Read::read(&mut file, &mut buffer)?;
        if read == 0 {
            return Ok(hex(&hash.finalize()));
        }
        hash.update(&buffer[..read]);
    }
}

pub async fn bytes(url: &str, limit: usize) -> Result<Vec<u8>> {
    let mut response = client().get(url).timeout(Duration::from_secs(15)).send().await?.error_for_status()?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if data.len() + chunk.len() > limit {
            return Err(Problem::new("network", "answer too large"));
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

pub async fn download(url: &str, expected: &str, size: u64, target: &Path, step: &mut impl FnMut(u64)) -> Result<()> {
    let part = target.with_added_extension("part");
    let (mut seen, mut tries) = (0, 0);
    let result = loop {
        let mut count = |done| {
            if done > seen {
                step(done - seen);
                seen = done;
            }
        };
        let result = fetch(url, expected, size, &part, &mut count).await;
        tries += 1;
        if tries == 3 || !result.as_ref().is_err_and(|problem| ["network", "server"].contains(&problem.code)) {
            break result;
        }
        sleep(PAUSE).await;
    };
    if result.is_err() {
        let _ = fs::remove_file(&part).await;
        return result;
    }
    fs::rename(&part, target).await?;
    Ok(())
}

async fn fetch(url: &str, expected: &str, size: u64, part: &Path, count: &mut impl FnMut(u64)) -> Result<()> {
    let mut response = client().get(url).send().await?.error_for_status()?;
    let mut file = fs::File::create(part).await?;
    let mut hash = Sum::new(expected);
    let mut done = 0;
    while let Some(chunk) = response.chunk().await? {
        done += chunk.len() as u64;
        if done > size {
            return Err(Problem::new("hash", "larger than announced"));
        }
        hash.update(&chunk);
        file.write_all(&chunk).await?;
        count(done);
    }
    // Tausende kleine Dateien von Minecraft prüft der Minecraft Launcher ohnehin nochmal
    if matches!(hash, Sum::Strong(_)) { file.sync_all().await? } else { file.flush().await? }
    drop(file);
    if !hash.end().eq_ignore_ascii_case(expected) {
        return Err(Problem::new("hash", "wrong checksum"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use tokio::{io::AsyncReadExt, net::TcpListener};

    use super::*;
    use crate::testing::Folder;

    #[tokio::test]
    async fn tries_again_when_the_connection_breaks() {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let data = vec![7; 300_000];
        let (listener, body) = (TcpListener::bind("127.0.0.1:0").await.unwrap(), data.clone());
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 4096]).await;
                let end = [0, 200_000, 100_000, 300_000][COUNT.fetch_add(1, Ordering::Relaxed) as usize % 4];
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await;
                let _ = stream.write_all(&body[..end]).await;
            }
        });
        let folder = Folder::new();
        let (target, hash) = (folder.join("a.jar"), hex(&Sha512::digest(&data)));
        let mut sum = 0;
        let size = data.len() as u64;
        // Die ersten drei Versuche scheitern, erst der nächste Aufruf klappt
        assert_eq!(download(&url, &hash, size, &target, &mut |more| sum += more).await.unwrap_err().code, "network");
        assert!(sum <= 200_000 && std::fs::read_dir(&*folder).unwrap().count() == 0);
        sum = 0;
        download(&url, &hash, size, &target, &mut |more| sum += more).await.unwrap();
        assert_eq!((sum, std::fs::read(&target).unwrap() == data), (size, true));
        // Falscher Inhalt wird nicht noch einmal geladen
        COUNT.store(3, Ordering::Relaxed);
        assert_eq!(download(&url, "00", size, &target, &mut |_| {}).await.unwrap_err().code, "hash");
        assert_eq!(COUNT.load(Ordering::Relaxed), 4);
    }
}
