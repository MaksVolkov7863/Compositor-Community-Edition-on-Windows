//! Recovery copies of unsaved documents, in the application's own data folder.
//!
//! Every run writes to a folder of its own and keeps a lock file in it open, so another
//! running copy of the program doesn't take its documents for abandoned ones.

use compositor_format::{CompDocument, CompPackage};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const LOCK: &str = "lock";

#[derive(Debug, Serialize, Deserialize)]
struct Meta {
    title: String,
    saved_at: u64,
    #[serde(default, flatten)]
    origin: Origin,
}

/// Where the document came from, so that saving after a crash goes back there.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Origin {
    #[serde(default)]
    pub file: Option<PathBuf>,
    /// The file was already saved by this program, not only opened from a Mac.
    #[serde(default)]
    pub written_here: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub session: String,
    pub id: String,
    pub title: String,
    /// Milliseconds since 1970.
    pub saved_at: u64,
    /// The document's own file, if it can be saved back there.
    pub file_path: Option<PathBuf>,
    pub written_here: bool,
}

impl Meta {
    fn read(path: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }

    /// The project file, unless it is gone or was written to after this copy was made.
    fn file(&self) -> Option<PathBuf> {
        let file = self.origin.file.as_ref()?;
        let project = file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("comp"));
        let written = fs::metadata(file).ok()?.modified().ok()?;
        let written = written.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
        (project && written <= self.saved_at).then(|| file.clone())
    }
}

struct Session {
    root: PathBuf,
    name: String,
    _lock: File,
}

static SESSION: OnceLock<Result<Session, String>> = OnceLock::new();

fn root() -> PathBuf {
    super::window_state_path().with_file_name("recovery")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Names come from the page: nothing that could lead out of the folder.
fn checked(name: &str) -> Result<&str, String> {
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if name.is_empty() || name.len() > 80 || !plain {
        return Err("Invalid recovery name".into());
    }
    Ok(name)
}

impl Session {
    fn open(root: PathBuf, name: String) -> Result<Self, String> {
        let dir = root.join(&name);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let lock = File::create(dir.join(LOCK)).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| e.to_string())?;
        Ok(Self {
            root,
            name,
            _lock: lock,
        })
    }

    fn dir(&self, session: Option<&str>) -> Result<PathBuf, String> {
        Ok(self.root.join(checked(session.unwrap_or(&self.name))?))
    }

    fn save(
        &self,
        id: &str,
        title: &str,
        origin: &Origin,
        doc: &CompDocument,
    ) -> Result<(), String> {
        let dir = self.dir(None)?;
        CompPackage::save(dir.join(format!("{}.comp", checked(id)?)), doc)
            .map_err(|e| e.to_string())?;
        let meta = Meta {
            title: title.to_string(),
            saved_at: now(),
            origin: origin.clone(),
        };
        let json = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;
        fs::write(dir.join(format!("{id}.json")), json).map_err(|e| e.to_string())
    }

    /// Documents of runs that are over, and of this one if its page was reloaded.
    fn list(&self) -> Vec<Item> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.root).into_iter().flatten().flatten() {
            let dir = entry.path();
            let Some(session) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !dir.is_dir() || (session != self.name && in_use(&dir)) {
                continue;
            }
            let before = found.len();
            for file in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = file.path();
                if path.extension().and_then(|e| e.to_str()) != Some("comp") {
                    continue;
                }
                let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if checked(id).is_err() {
                    continue;
                }
                let meta = Meta::read(&path.with_extension("json"));
                let file_path = meta.as_ref().and_then(Meta::file);
                found.push(Item {
                    session: session.clone(),
                    id: id.to_string(),
                    title: meta
                        .as_ref()
                        .map_or_else(|| "Untitled".to_string(), |m| m.title.clone()),
                    written_here: meta.as_ref().is_some_and(|m| m.origin.written_here),
                    file_path,
                    saved_at: meta.map_or(0, |m| m.saved_at),
                });
            }
            if found.len() == before && session != self.name {
                remove_session(&dir);
            }
        }
        found.sort_by_key(|item| std::cmp::Reverse(item.saved_at));
        found
    }

    fn load(&self, session: &str, id: &str) -> Result<CompDocument, String> {
        let path = self
            .dir(Some(session))?
            .join(format!("{}.comp", checked(id)?));
        CompPackage::load(path).map_err(|e| e.to_string())
    }

    fn file_of(&self, session: &str, id: &str) -> Option<PathBuf> {
        let dir = self.dir(Some(session)).ok()?;
        Meta::read(&dir.join(format!("{}.json", checked(id).ok()?)))?.file()
    }

    fn discard(&self, session: Option<&str>, id: &str) -> Result<(), String> {
        let dir = self.dir(session)?;
        let id = checked(id)?;
        for extension in ["comp", "json"] {
            match fs::remove_file(dir.join(format!("{id}.{extension}"))) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => {}
            }
        }
        Ok(())
    }
}

fn in_use(dir: &Path) -> bool {
    match File::open(dir.join(LOCK)) {
        Ok(lock) => lock.try_lock().is_err(),
        Err(_) => false,
    }
}

/// Removes only what this module writes; the folder goes if nothing else is in it.
fn remove_session(dir: &Path) {
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = file.path();
        let ours = matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("comp" | "json" | "tmp" | "bak")
        ) || file.file_name() == LOCK;
        if ours {
            let _ = fs::remove_file(path);
        }
    }
    let _ = fs::remove_dir(dir);
}

fn session() -> Result<&'static Session, String> {
    SESSION
        .get_or_init(|| {
            let name = format!("{}-{}", now(), std::process::id());
            Session::open(root(), name)
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub fn save(id: &str, title: &str, origin: &Origin, doc: &CompDocument) -> Result<(), String> {
    session()?.save(id, title, origin, doc)
}

pub fn file_of(name: &str, id: &str) -> Option<PathBuf> {
    session().ok()?.file_of(name, id)
}

pub fn list() -> Vec<Item> {
    session().map(Session::list).unwrap_or_default()
}

pub fn load(name: &str, id: &str) -> Result<CompDocument, String> {
    session()?.load(name, id)
}

pub fn discard(name: Option<&str>, id: &str) -> Result<(), String> {
    session()?.discard(name, id)
}

/// The program closes normally: nothing of this run needs recovering.
pub fn remove_own() {
    if let Some(Ok(session)) = SESSION.get() {
        if let Ok(dir) = session.dir(None) {
            remove_session(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> CompDocument {
        let manifest = serde_json::from_str(include_str!(
            "../../crates/compositor-format/tests/fixtures/windows-manifest.json"
        ))
        .unwrap();
        CompDocument {
            manifest,
            assets: Default::default(),
        }
    }

    #[test]
    fn abandoned_copies_are_found_and_running_ones_are_not() {
        let root = std::env::temp_dir().join(format!("compositor-recovery-{}", now()));
        let doc = {
            let mut doc = document();
            for layer in &mut doc.manifest.layers {
                layer.image_file = None;
                layer.mask_file = None;
            }
            doc
        };

        let crashed = Session::open(root.clone(), "one".into()).unwrap();
        let file = root.join("Poster.comp");
        fs::write(&file, "project").unwrap();
        let origin = Origin {
            file: Some(file.clone()),
            written_here: true,
        };
        std::thread::sleep(std::time::Duration::from_millis(20));
        crashed.save("tab-1", "Poster", &origin, &doc).unwrap();
        let next = Session::open(root.clone(), "two".into()).unwrap();
        assert!(next.list().is_empty(), "the first run is still going");

        drop(crashed);
        let found = next.list();
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].title.as_str(), found[0].session.as_str()),
            ("Poster", "one")
        );
        assert_eq!(found[0].file_path.as_ref(), Some(&file));
        assert!(found[0].written_here);
        assert_eq!(next.file_of("one", "tab-1").as_ref(), Some(&file));
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&file, "saved again elsewhere").unwrap();
        assert_eq!(
            next.file_of("one", "tab-1"),
            None,
            "it is newer than the copy"
        );
        fs::remove_file(&file).unwrap();
        assert_eq!(next.list()[0].file_path, None);

        let loaded = next.load("one", "tab-1").unwrap();
        assert_eq!(loaded.manifest.layers.len(), doc.manifest.layers.len());

        next.discard(Some("one"), "tab-1").unwrap();
        assert!(next.list().is_empty());
        assert!(!root.join("one").exists(), "an empty run is cleaned up");

        assert!(next.load("..", "tab-1").is_err());
        assert!(next.discard(None, "../two/lock").is_err());
        drop(next);
        remove_session(&root.join("two"));
        let _ = fs::remove_dir(&root);
    }
}
