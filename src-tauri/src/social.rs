use std::{
    fs,
    io::{ErrorKind, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::{Value, json};

use crate::{error::Result, import, profile::replace};

#[derive(Debug, PartialEq, Serialize)]
pub struct Friend {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    key: String,
    pub server: Option<String>,
    // Spielt in der eigenen Welt und lässt Freunde rein, dorthin geht es nur im Spiel
    pub world: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Off,
    // An, aber PaperClient lief seitdem noch nicht
    Waiting,
    // Der Schlüssel fehlt oder ist abgelaufen, einmal spielen hilft
    Stale,
    Ready,
    // Der Dienst antwortet nicht
    Offline,
}

#[derive(Default)]
pub struct Friends {
    pub state: State,
    pub list: Vec<Friend>,
    // Nur für GET /v1/where, nie ins Fenster und nie ins Log
    pub key: Option<String>,
    pub until: u64,
}

impl Friends {
    pub fn rank(&self) -> u8 {
        self.state as u8
    }
}

fn file(root: &Path) -> PathBuf {
    root.join("paperclient-friends.json")
}

pub fn enabled(root: &Path) -> bool {
    file(root).is_file()
}

pub fn switch(root: &Path, on: bool) -> Result<()> {
    let file = file(root);
    if on {
        if !file.exists() {
            fs::create_dir_all(root)?;
            replace(&file, b"{}")?;
        }
        return Ok(());
    }
    match fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

pub fn friends(root: &Path, now: u64) -> Friends {
    let Ok(text) = fs::read(file(root)) else {
        return Friends::default();
    };
    let json: Value = serde_json::from_slice(&text).unwrap_or_default();
    let Some(list) = json["friends"].as_array() else {
        return Friends { state: State::Waiting, ..Friends::default() };
    };
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let list = list
        .iter()
        .filter_map(|one| Some(Friend { id: text(&one["id"])?, name: text(&one["name"])?, key: text(&one["key"])?, server: None, world: false }))
        .collect();
    // Der Schlüssel landet in einer Kopfzeile, darum nur diese Zeichen
    let key = text(&json["key"]).filter(|key| {
        json["until"].as_u64().is_some_and(|until| until > now) && key.len() < 200 && key.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.')
    });
    Friends { state: if key.is_some() { State::Ready } else { State::Stale }, list, key, until: json["until"].as_u64().unwrap_or(0) }
}

// `answer` ist die Antwort von GET /v1/where
pub fn locate(list: &mut [Friend], answer: &Value) {
    for friend in list {
        let place = answer["servers"][&friend.key].as_str();
        friend.world = place.is_some_and(|place| place.starts_with("world-"));
        friend.server = place.filter(|_| !friend.world).and_then(public);
    }
}

// Nur Adressen aus dem Internet, wie `Joining.publicAddress` im Client
pub fn public(address: &str) -> Option<String> {
    let (host, port) = split(address)?;
    let bare = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_lowercase();
    let open = match bare.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => open4(ip),
        Ok(IpAddr::V6(ip)) => open6(ip),
        Err(_) => {
            let home = [".localhost", ".local", ".lan", ".home", ".internal", ".home.arpa", ".fritz.box"];
            let part = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte));
            // Endet es auf eine Zahl, ist es eine verkürzte IP und kein Name
            let number = bare.rsplit('.').next().is_some_and(|last| last.bytes().all(|byte| byte.is_ascii_digit()) || last.starts_with("0x"));
            bare.contains('.') && bare.split('.').all(part) && !number && !home.iter().any(|end| bare.ends_with(end))
        }
    };
    let shown = if bare.contains(':') { format!("[{bare}]") } else { bare };
    open.then(|| if port == 25565 { shown.clone() } else { format!("{shown}:{port}") })
}

fn split(address: &str) -> Option<(&str, u16)> {
    let address = address.trim();
    if address.is_empty() || address.len() > 255 {
        return None;
    }
    let end = if address.starts_with('[') { address.find(']')? + 1 } else { address.find(':').unwrap_or(address.len()) };
    let (host, rest) = address.split_at(end);
    let port = if rest.is_empty() { 25565 } else { rest.strip_prefix(':')?.parse().ok().filter(|port| *port != 0)? };
    Some((host, port))
}

fn open4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_multicast() || ip.is_broadcast() || a == 0 || a == 100 && b & 0xC0 == 64)
}

fn open6(ip: Ipv6Addr) -> bool {
    match ip.to_ipv4_mapped() {
        Some(ip) => open4(ip),
        None => !(ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() || ip.segments()[0] & 0xFE00 == 0xFC00 || ip.segments()[0] & 0xFFC0 == 0xFE80),
    }
}

// PaperClient liest das im Hauptmenü und verbindet. Eigene Server dürfen auch im Heimnetz stehen
pub fn join(root: &Path, address: &str, now: u64) -> Result<()> {
    let clean = split(address).is_some() && address.trim().chars().all(|sign| sign.is_alphanumeric() || "._:[]-".contains(sign));
    if !clean {
        return Err(std::io::Error::from(ErrorKind::InvalidInput).into());
    }
    let folder = root.join("config");
    fs::create_dir_all(&folder)?;
    Ok(replace(&folder.join("paperclient-join.json"), json!({"address": address.trim(), "time": now}).to_string().as_bytes())?)
}

#[derive(Debug, Serialize)]
pub struct Place {
    name: String,
    address: String,
    icon: Option<String>,
    favourite: bool,
}

// Die Serverliste der Instanz, Favoriten aus PaperClient zuerst
pub fn places(root: &Path) -> Vec<Place> {
    let config: Value = fs::read(root.join("config/paperclient.json")).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default();
    let icon = |icon: String| {
        let plain = icon.len() < 100_000 && icon.starts_with("iVBOR") && icon.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b));
        plain.then(|| format!("data:image/png;base64,{icon}"))
    };
    let mut all: Vec<_> = import::list(&root.join("servers.dat"))
        .unwrap_or_default()
        .into_iter()
        .filter(|server| !server.address.trim().is_empty())
        .map(|server| Place {
            favourite: config["servers"][server.address.trim().to_lowercase()]["star"] == true,
            name: uncolored(&server.name),
            icon: icon(server.icon),
            address: server.address,
        })
        .collect();
    all.sort_by_key(|place| !place.favourite);
    all
}

fn uncolored(name: &str) -> String {
    let mut signs = name.chars();
    let mut plain = String::new();
    while let Some(sign) = signs.next() {
        if sign == '\u{a7}' {
            signs.next();
        } else {
            plain.push(sign);
        }
    }
    plain
}

// Spieler gerade online und Plätze. Ohne Antwort steht dort nichts, manche Server verstecken sich hinter SRV-Einträgen
pub fn ping(address: &str) -> Option<(u32, u32)> {
    let (host, port) = split(address)?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let end = Instant::now() + Duration::from_secs(5);
    let target = (host, port).to_socket_addrs().ok()?.next()?;
    let mut stream = TcpStream::connect_timeout(&target, Duration::from_secs(3)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    stream.set_write_timeout(Some(Duration::from_secs(3))).ok()?;
    stream.write_all(&hello(host, port)).ok()?;
    let mut data = Vec::new();
    let mut part = [0; 8192];
    loop {
        let count = stream.read(&mut part).ok()?;
        data.extend(&part[..count]);
        if let Some(found) = answer(&data) {
            return found;
        }
        if count == 0 || data.len() > 1 << 20 || Instant::now() > end {
            return None;
        }
    }
}

fn hello(host: &str, port: u16) -> Vec<u8> {
    let mut packet = vec![0, 0];
    varint(host.len(), &mut packet);
    packet.extend(host.as_bytes());
    packet.extend(port.to_be_bytes());
    packet.push(1);
    let mut all = Vec::new();
    varint(packet.len(), &mut all);
    all.extend(packet);
    all.extend([1, 0]);
    all
}

fn varint(mut value: usize, out: &mut Vec<u8>) {
    while value > 127 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

fn number(data: &mut &[u8]) -> Option<usize> {
    let mut value = 0;
    for shift in 0..5 {
        let (first, rest) = data.split_first()?;
        *data = rest;
        value |= usize::from(first & 127) << (7 * shift);
        if first & 128 == 0 {
            return Some(value);
        }
    }
    None
}

// None heißt: noch nicht alles da
fn answer(mut data: &[u8]) -> Option<Option<(u32, u32)>> {
    let length = number(&mut data)?;
    let mut packet = data.get(..length)?;
    let text = (|| {
        let id = number(&mut packet)?;
        let length = number(&mut packet)?;
        packet.get(..length).filter(|_| id == 0)
    })();
    let json: Value = text.and_then(|text| serde_json::from_slice(text).ok()).unwrap_or_default();
    let count = |name: &str| json["players"][name].as_u64().and_then(|count| u32::try_from(count).ok());
    Some(count("online").zip(count("max")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    #[test]
    fn friends_only_when_switched_on() {
        let root = Folder::new();
        assert_eq!(friends(&root, 5).state, State::Off);
        switch(&root, true).unwrap();
        assert_eq!(friends(&root, 5).state, State::Waiting);
        let text = r#"{"key":"aa.9.ff","until":9,"friends":[{"id":"1","name":"Alex","key":"a1"},{"id":"2","name":"Steve","key":"b2"},{"id":"3","name":"Kim","key":"c3"},{"name":"broken"}]}"#;
        fs::write(file(&root), text).unwrap();
        switch(&root, true).unwrap();
        let mut found = friends(&root, 5);
        assert_eq!((&found.state, found.key.as_deref(), found.list.len()), (&State::Ready, Some("aa.9.ff"), 3));
        locate(&mut found.list, &json!({"servers": {"a1": "Play.Example.net:25565", "b2": "world-00", "c3": "192.168.0.4", "zz": "x.net"}}));
        assert_eq!(found.list.iter().map(|f| (f.server.as_deref(), f.world)).collect::<Vec<_>>(), [(Some("play.example.net"), false), (None, true), (None, false)]);
        assert_eq!((friends(&root, 9).state, friends(&root, 9).key), (State::Stale, None));
        fs::write(file(&root), text.replace("aa.9.ff", "aa\\r\\nX: 1")).unwrap();
        assert_eq!(friends(&root, 5).key, None);
        switch(&root, false).unwrap();
        switch(&root, false).unwrap();
        assert_eq!(friends(&root, 5).state, State::Off);
    }

    #[test]
    fn reads_the_player_count() {
        let json = br#"{"players":{"online":7,"max":100}}"#;
        let mut packet = vec![0];
        varint(json.len(), &mut packet);
        packet.extend(json);
        let mut data = Vec::new();
        varint(packet.len(), &mut data);
        data.extend(packet);
        assert_eq!(answer(&data), Some(Some((7, 100))));
        assert_eq!(answer(&data[..20]), None);
        assert_eq!(answer(&[2, 0, 9]), Some(None));
        assert_eq!(&hello("a.net", 25565)[..], b"\x0b\0\0\x05a.net\x63\xdd\x01\x01\0");
        assert_eq!(uncolored("\u{a7}aGreen \u{a7}lbold\u{a7}"), "Green bold");
    }

    #[test]
    fn only_public_addresses() {
        for (address, wanted) in [("a.net", "a.net"), ("A.net.:25570", "a.net:25570"), ("8.8.8.8", "8.8.8.8"), ("[2001:4860::1]:5", "[2001:4860::1]:5")] {
            assert_eq!(public(address).as_deref(), Some(wanted));
        }
        for address in ["", "localhost", "pc.lan", "10.0.0.1", "127.1", "0x7f.1", "100.64.0.1", "[::1]", "[fd00::1]", "[::ffff:10.0.0.1]", "a.net:0", "a.net:99999", "a..net", "a b.net", "ä.net"] {
            assert_eq!(public(address), None, "{address}");
        }
    }

    #[test]
    fn join_leaves_a_note() {
        let root = Folder::new();
        join(&root, " 192.168.0.4:25570 ", 7).unwrap();
        assert_eq!(fs::read_to_string(root.join("config/paperclient-join.json")).unwrap(), r#"{"address":"192.168.0.4:25570","time":7}"#);
        for bad in ["", "a b", "a.net/x", "a.net:x"] {
            assert!(join(&root, bad, 7).is_err(), "{bad}");
        }
    }
}
