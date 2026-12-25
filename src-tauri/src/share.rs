use serde::Serialize;

const HEAD: &str = "PC1";
pub const MOST: usize = 200;

// Alles steckt im Code selbst, er braucht keinen Server. Dateien kommen direkt von Modrinth
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Shared {
    pub name: String,
    pub color: String,
    pub minecraft: String,
    // Versions-IDs von Modrinth
    pub mods: Vec<String>,
    pub shaders: Vec<String>,
}

impl Shared {
    pub fn code(&self) -> String {
        let name: String = self.name.bytes().map(|byte| format!("{byte:02x}")).collect();
        [HEAD, &self.minecraft, &self.color, &name, &self.mods.concat(), &self.shaders.concat()].join("_")
    }

    // Kommt von Fremden: alles prüfen, bevor es irgendwo landet
    pub fn read(text: &str) -> Option<Self> {
        // Chats brechen lange Zeilen um
        let text: String = text.chars().filter(|sign| !sign.is_whitespace()).collect();
        let parts: Vec<_> = text.split('_').collect();
        let [HEAD, minecraft, color, name, mods, shaders] = parts[..] else { return None };
        let version = !minecraft.is_empty() && minecraft.len() <= 16 && minecraft.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.');
        let plain = color.len() <= 16 && color.bytes().all(|byte| byte.is_ascii_alphanumeric());
        if !version || !plain || name.len() > 256 {
            return None;
        }
        let bytes = pieces(name, 2)?.iter().map(|pair| u8::from_str_radix(pair, 16).ok()).collect::<Option<Vec<_>>>()?;
        let name: String = String::from_utf8(bytes).ok()?.chars().filter(|sign| !sign.is_control()).collect();
        let (mods, shaders) = (pieces(mods, 8)?, pieces(shaders, 8)?);
        (mods.len() + shaders.len() <= MOST).then(|| Self { name, color: color.into(), minecraft: minecraft.into(), mods, shaders })
    }
}

// Eine Versions-ID hat bei Modrinth immer acht Zeichen
pub fn id(text: &str) -> bool {
    text.len() == 8 && text.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn pieces(text: &str, size: usize) -> Option<Vec<String>> {
    let fits = text.len().is_multiple_of(size) && text.bytes().all(|byte| byte.is_ascii_alphanumeric());
    fits.then(|| text.as_bytes().chunks(size).map(|part| String::from_utf8_lossy(part).into_owned()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_there_and_back() {
        let shared = Shared {
            name: "Bauen & Übung_1".into(),
            color: "blue".into(),
            minecraft: "26.4".into(),
            mods: vec!["AbCd1234".into(), "zzzzzzzz".into()],
            shaders: vec![],
        };
        let code = shared.code();
        assert_eq!(Shared::read(&code), Some(shared.clone()));
        assert_eq!(Shared::read(&format!(" {}\n{} ", &code[..20], &code[20..])), Some(shared));
    }

    #[test]
    fn refuses_nonsense() {
        let long = format!("PC1_26.4_blue_41_{}_", "a".repeat(8 * 201));
        for code in ["", "PC1", "PC2_26.4_blue_41__", "PC1_../x_blue_41__", "PC1_26.4_blue_4__", "PC1_26.4_blue_zz__", "PC1_26.4_blue_ff__", "PC1_26.4_blue_41_abc_", "PC1_26.4_blue_41_abc/defg_", "PC1_26.4_blue_41___", &long] {
            assert_eq!(Shared::read(code), None, "{code}");
        }
        assert!(Shared::read("PC1_26.4_blue_41__").is_some());
    }
}
