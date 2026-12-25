use std::io::{Error, ErrorKind};

use serde::Serialize;

pub type Result<T> = std::result::Result<T, Problem>;

#[derive(Debug, Serialize)]
pub struct Problem {
    pub code: &'static str,
    pub detail: String,
}

impl Problem {
    pub fn new(code: &'static str, detail: impl ToString) -> Self {
        Self { code, detail: detail.to_string() }
    }
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        let code = match error.kind() {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "full",
            ErrorKind::PermissionDenied | ErrorKind::ResourceBusy => "denied",
            // Windows: Datei wird gerade von einem anderen Programm benutzt
            _ if cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)) => "denied",
            _ => "disk",
        };
        Self::new(code, error)
    }
}

impl From<reqwest::Error> for Problem {
    fn from(error: reqwest::Error) -> Self {
        // Der Server ist da, hat aber nicht, was wir brauchen
        Self::new(if error.is_status() { "server" } else { "network" }, error.without_url())
    }
}
