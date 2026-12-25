pub mod settings;
pub mod state;
pub mod tpf0;

pub use settings::{IconSize, ProgramSettings};
pub use tpf0::Root;

use std::path::Path;

#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    Codec(tpf0::Error),
    WrongClass(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(e) => write!(f, "{e}"),
            LoadError::Codec(e) => write!(f, "fsc.db: {e}"),
            LoadError::WrongClass(c) => write!(f, "fsc.db: unexpected root class {c:?}"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<std::io::Error> for LoadError {
    fn from(e: std::io::Error) -> Self {
        LoadError::Io(e)
    }
}

impl From<tpf0::Error> for LoadError {
    fn from(e: tpf0::Error) -> Self {
        LoadError::Codec(e)
    }
}

/// Reads `fsc.db` and decodes it into the typed settings struct.
pub fn load(path: &Path) -> Result<ProgramSettings, LoadError> {
    let bytes = std::fs::read(path)?;
    let root = tpf0::parse(&bytes)?;
    if root.class != b"TProgramSettings" {
        return Err(LoadError::WrongClass(
            String::from_utf8_lossy(&root.class).into_owned(),
        ));
    }
    Ok(ProgramSettings::from_props(root.props))
}

/// Encodes settings back to the exact `fsc.db` byte layout.
pub fn to_bytes(s: &ProgramSettings) -> Vec<u8> {
    tpf0::encode(&Root {
        class: b"TProgramSettings".to_vec(),
        name: Vec::new(),
        props: s.to_props(),
    })
}

pub fn save(path: &Path, s: &ProgramSettings) -> Result<(), LoadError> {
    std::fs::write(path, to_bytes(s))?;
    Ok(())
}
