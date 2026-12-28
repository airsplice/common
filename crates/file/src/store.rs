//! What an app keeps for itself between launches: its working copy of a
//! show and its session, each one JSON file in the app's config folder.
//!
//! These are not `.airsplice` files and no other tool reads them, but a
//! working copy can be the only copy of a show, so they are kept with the
//! same care:
//!
//! - A file names its version, in a `version` key beside the document's
//!   own keys. A file without one (written before these files had
//!   versions) is version 1. Adding an optional key never changes the
//!   version, so an older build still reads what a newer one wrote.
//! - A file that cannot be read, or that names a version newer than this
//!   build knows, is never used as if it were empty and never written
//!   over. It is moved to a name beside it that nothing else has
//!   (`working.rejected.json`, then `working.rejected-2.json`), and the
//!   caller is told ([`Loaded::SetAside`]) so it can say so on screen.
//! - A write goes to a temporary file of its own, is synced, and is renamed
//!   into place, so a crash or a power cut leaves the old file or the new
//!   one, never half of either.
//!
//! ```no_run
//! use airsplice_file::store::{Loaded, Store};
//! # #[derive(Default, serde::Serialize, serde::Deserialize)] struct Session { volume: f32 }
//! # let folder = std::path::PathBuf::new();
//! let store = Store::new(folder.join("session.json"), 1);
//! let session: Session = match store.load() {
//!     Loaded::Read(session) => session,
//!     Loaded::Missing => Session::default(),
//!     Loaded::SetAside(aside) => {
//!         eprintln!("{}", aside.notice("The session kept from last time"));
//!         Session::default()
//!     }
//! };
//! store.save(&session).unwrap();
//! ```

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use serde::de::DeserializeOwned;

const VERSION_KEY: &str = "version";

/// One kept document: where it is, and the newest version of it this build
/// reads (which is the one it writes).
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    newest: u64,
    /// A file that could not be used could not be moved aside either: it
    /// is still at `path`, and nothing is written over it.
    in_the_way: AtomicBool,
    /// The file is made for this user alone to read.
    private: bool,
    /// The key the version is kept under.
    key: &'static str,
}

/// What [`Store::load`] found.
#[derive(Debug)]
pub enum Loaded<T> {
    /// No file: nothing has been kept yet.
    Missing,
    Read(T),
    /// There was a file and it was not used. Start from an empty document
    /// and show [`SetAside::notice`].
    SetAside(SetAside),
}

/// A kept file that was not used.
#[derive(Debug)]
pub struct SetAside {
    pub reason: Reason,
    /// Where the file is now. None when it could not be moved: it is still
    /// where it was, and [`Store::save`] refuses to replace it.
    pub aside: Option<PathBuf>,
}

/// Why a kept file was not used.
#[derive(Debug, PartialEq, Eq)]
pub enum Reason {
    /// It could not be read as this kind of document.
    Unreadable(String),
    /// Written by a newer version of the app.
    Newer { version: u64, newest: u64 },
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Unreadable(e) => f.write_str(e),
            Reason::Newer { version, newest } => write!(f, "it was written by a newer version of this app (version {version}; this reads up to {newest})"),
        }
    }
}

impl SetAside {
    /// A sentence for the operator. `what` names the document, as in "The
    /// show kept from last time".
    pub fn notice(&self, what: &str) -> String {
        match self.aside.as_deref().and_then(Path::file_name) {
            Some(name) => format!("{what} was not opened ({}); it is set aside as {}", self.reason, name.to_string_lossy()),
            None => format!("{what} was not opened ({}); it could not be set aside, so nothing will be kept until it is moved", self.reason),
        }
    }
}

/// Just the version of a kept file, from under `key`. Everything else is
/// skipped, not read.
fn peek(bytes: &[u8], key: &str) -> Result<Option<serde_json::Value>, serde_json::Error> {
    struct Peek<'a>(&'a str);
    impl<'de> serde::de::Visitor<'de> for Peek<'_> {
        type Value = Option<serde_json::Value>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a JSON object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut version = None;
            while let Some(k) = map.next_key::<std::borrow::Cow<str>>()? {
                if k == self.0 {
                    version = Some(map.next_value()?);
                } else {
                    map.next_value::<serde::de::IgnoredAny>()?;
                }
            }
            Ok(version)
        }
    }
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let version = serde::Deserializer::deserialize_map(&mut de, Peek(key))?;
    de.end()?;
    Ok(version)
}

impl Store {
    /// The document kept at `path`. `newest` is the version this build
    /// writes, from 1; a file naming a later one is set aside.
    pub fn new(path: impl Into<PathBuf>, newest: u64) -> Store {
        Store { path: path.into(), newest: newest.max(1), in_the_way: AtomicBool::new(false), private: false, key: VERSION_KEY }
    }

    /// The same store, for a document that holds keys or passwords: the
    /// file is made readable by this user alone (Unix mode 0600), and so
    /// is the temporary file a write goes through.
    pub fn private(mut self) -> Store {
        self.private = true;
        self
    }

    /// The same store, keeping the version under `key` and not `version`:
    /// for a document that may have a `version` key of its own. A type
    /// that keeps keys it does not know must drop this one when it reads,
    /// or it would be written a second time.
    pub fn keyed(mut self, key: &'static str) -> Store {
        self.key = key;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The kept document. Its type must not have a field called `version`:
    /// that key is the store's.
    pub fn load<T: DeserializeOwned>(&self) -> Loaded<T> {
        self.load_with(|_, bytes| serde_json::from_slice(bytes).map_err(|e| e.to_string()))
    }

    /// The kept document, read by `read` from the file's version (1 to
    /// the newest) and its bytes. For a caller that reads older versions
    /// differently, or checks what it read: an error from `read` sets the
    /// file aside like any other that cannot be used.
    ///
    /// A file that is JSON but not an object (a bare list, as some of
    /// these files once were) has nowhere to name a version: it is handed
    /// to `read` as version 1, to read or refuse.
    pub fn load_with<T>(&self, read: impl FnOnce(u64, &[u8]) -> Result<T, String>) -> Loaded<T> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::Missing,
            Err(e) => return Loaded::SetAside(self.set_aside(Reason::Unreadable(e.to_string()))),
        };
        // Not an object, but JSON all the same: from before versions.
        let object = bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{');
        let version = match peek(&bytes, self.key) {
            _ if !object => match serde_json::from_slice::<serde::de::IgnoredAny>(&bytes) {
                Ok(_) => 1,
                Err(e) => return Loaded::SetAside(self.set_aside(Reason::Unreadable(e.to_string()))),
            },
            Ok(None) => 1,
            Ok(Some(v)) => match v.as_u64().filter(|v| *v >= 1) {
                Some(v) => v,
                None => return Loaded::SetAside(self.set_aside(Reason::Unreadable(format!("{}: a whole number from 1", self.key)))),
            },
            Err(e) => return Loaded::SetAside(self.set_aside(Reason::Unreadable(e.to_string()))),
        };
        if version > self.newest {
            return Loaded::SetAside(self.set_aside(Reason::Newer { version, newest: self.newest }));
        }
        match read(version, &bytes) {
            Ok(document) => Loaded::Read(document),
            Err(e) => Loaded::SetAside(self.set_aside(Reason::Unreadable(e))),
        }
    }

    /// Move the file out of the way, for a caller that read it and then
    /// found it could not use it. [`Store::load_with`] does this itself.
    pub fn set_aside(&self, reason: Reason) -> SetAside {
        let aside = self.move_aside();
        // Still there: a save would destroy it.
        self.in_the_way.store(aside.is_none() && self.path.exists(), Ordering::Relaxed);
        SetAside { reason, aside }
    }

    /// Rename the file to the first free `<stem>.rejected[-n].<ext>`.
    fn move_aside(&self) -> Option<PathBuf> {
        let stem = self.path.file_stem()?.to_string_lossy().into_owned();
        let ext = self.path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        (1..1000u32)
            .map(|n| self.path.with_file_name(if n == 1 { format!("{stem}.rejected{ext}") } else { format!("{stem}.rejected-{n}{ext}") }))
            // `symlink_metadata`: a dangling link is a name taken too.
            .find(|to| to.symlink_metadata().is_err())
            .filter(|to| std::fs::rename(&self.path, to).is_ok())
    }

    /// Keep `document`, which must serialize as a JSON object, as the
    /// newest version. The folder is made if it is not there.
    pub fn save<T: Serialize + ?Sized>(&self, document: &T) -> std::io::Result<()> {
        if self.in_the_way.load(Ordering::Relaxed) {
            if self.path.exists() {
                return Err(std::io::Error::other(format!("{} could not be read and could not be moved aside; it is not written over", self.path.display())));
            }
            // Someone has moved it.
            self.in_the_way.store(false, Ordering::Relaxed);
        }
        let bytes = self.versioned(serde_json::to_vec_pretty(document)?)?;
        if let Some(folder) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder)?;
        }
        crate::write_bytes_as(&self.path, &bytes, self.private)
    }

    /// `body`, a pretty-printed JSON object, with the version as its first
    /// key. Spliced in as text: a working show runs to megabytes and is
    /// kept at every edit, so it is not built a second time as a tree.
    fn versioned(&self, body: Vec<u8>) -> std::io::Result<Vec<u8>> {
        let invalid = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, what.to_string());
        if body.first() != Some(&b'{') {
            return Err(invalid("a kept document must be a JSON object"));
        }
        // Checked where tests run: a key written twice would be read back
        // as whichever the reader takes last.
        if cfg!(debug_assertions) && peek(&body, self.key).is_ok_and(|v| v.is_some()) {
            return Err(invalid(&format!("a kept document must not have a key called {}: that is the store's", self.key)));
        }
        let mut out = Vec::with_capacity(body.len() + 32);
        out.extend_from_slice(format!("{{\n  \"{}\": {}", self.key, self.newest).as_bytes());
        if body.iter().skip(1).find(|b| !b.is_ascii_whitespace()) == Some(&b'}') {
            out.extend_from_slice(b"\n}");
        } else {
            out.push(b',');
            out.extend_from_slice(&body[1..]);
        }
        Ok(out)
    }
}

/// Names a folder to keep every tool's settings in, in place of the
/// system's. For tests that run the tools: on Windows the system's folder
/// cannot be moved by changing the environment, as `HOME` moves it elsewhere.
pub const CONFIG_DIR_VAR: &str = "AIRSPLICE_CONFIG_DIR";

/// The folder the tools keep their settings folders in: the one
/// `AIRSPLICE_CONFIG_DIR` names when it is set, or else `system` (what the
/// system says, `dirs::config_dir()`).
pub fn config_dir(system: Option<PathBuf>) -> Option<PathBuf> {
    chosen_config_dir(std::env::var_os(CONFIG_DIR_VAR), system)
}

fn chosen_config_dir(named: Option<std::ffi::OsString>, system: Option<PathBuf>) -> Option<PathBuf> {
    named.filter(|n| !n.is_empty()).map(PathBuf::from).or(system)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Working {
        file: Option<PathBuf>,
        show: Vec<String>,
        dirty: bool,
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("airsplice-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    fn read<T>(loaded: Loaded<T>) -> T {
        match loaded {
            Loaded::Read(t) => t,
            Loaded::Missing => panic!("missing"),
            Loaded::SetAside(a) => panic!("set aside: {a:?}"),
        }
    }

    #[test]
    fn a_document_is_kept_with_its_version_and_read_back() {
        let dir = folder("round-trip");
        // The folder is not there yet, and nothing is kept.
        let store = Store::new(dir.join("config").join("working.json"), 3);
        assert!(matches!(store.load::<Working>(), Loaded::Missing));
        let working = Working { file: Some("Hamlet.airsplice".into()), show: vec!["one".into(), "two".into()], dirty: true };
        store.save(&working).unwrap();
        assert_eq!(read(store.load::<Working>()), working);
        // The version is the first key of an ordinary JSON object, and no
        // temporary file is left.
        let text = std::fs::read_to_string(store.path()).unwrap();
        assert!(text.starts_with("{\n  \"version\": 3,\n  \"file\": \"Hamlet.airsplice\""), "{text}");
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["version"], 3);
        assert_eq!(names(&dir.join("config")), ["working.json"]);
        // A caller that reads versions differently is told which this is.
        assert_eq!(read(store.load_with(|version, _| Ok(version))), 3);
        // A document with no keys is still an object with a version.
        #[derive(Serialize)]
        struct Empty {}
        store.save(&Empty {}).unwrap();
        assert_eq!(std::fs::read_to_string(store.path()).unwrap(), "{\n  \"version\": 3\n}");
        assert_eq!(read(store.load::<Working>()), Working::default());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_from_before_versions_is_read_as_version_one() {
        let dir = folder("unversioned");
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(dir.join("working.json"), 2);
        std::fs::write(store.path(), r#"{"file":null,"show":["kept"]}"#).unwrap();
        assert_eq!(read(store.load_with(|version, bytes| serde_json::from_slice::<Working>(bytes).map(|w| (version, w)).map_err(|e| e.to_string()))), (1, Working { show: vec!["kept".into()], ..Working::default() }));
        assert_eq!(names(&dir), ["working.json"], "a file that is read is left where it is");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_set_aside_and_never_written_over() {
        let dir = folder("unreadable");
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(dir.join("working.json"), 1);
        std::fs::write(store.path(), "{ half a show").unwrap();
        let Loaded::SetAside(first) = store.load::<Working>() else { panic!("used a file that is not JSON") };
        assert!(matches!(first.reason, Reason::Unreadable(_)));
        assert_eq!(first.aside, Some(dir.join("working.rejected.json")));
        let notice = first.notice("The show kept from last time");
        assert!(notice.starts_with("The show kept from last time was not opened (") && notice.ends_with("; it is set aside as working.rejected.json"), "{notice}");
        // Gone from its own name, so the next launch starts clean, and
        // whole under the new one.
        assert!(matches!(store.load::<Working>(), Loaded::Missing));
        assert_eq!(std::fs::read_to_string(dir.join("working.rejected.json")).unwrap(), "{ half a show");
        // The app carries on and keeps a new document. That does not touch
        // what was set aside.
        store.save(&Working::default()).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("working.rejected.json")).unwrap(), "{ half a show");
        // A second bad file does not take the first one's name. Valid
        // JSON of the wrong shape and a version that is not a number are
        // as unusable as bytes that are not JSON.
        for (bad, aside) in [(r#"{"show": 7}"#, "working.rejected-2.json"), (r#"{"version": "two"}"#, "working.rejected-3.json"), ("[1, 2]", "working.rejected-4.json")] {
            std::fs::write(store.path(), bad).unwrap();
            let Loaded::SetAside(a) = store.load::<Working>() else { panic!("used {bad}") };
            assert_eq!(a.aside, Some(dir.join(aside)));
            assert_eq!(std::fs::read_to_string(dir.join(aside)).unwrap(), bad);
        }
        assert_eq!(std::fs::read_to_string(dir.join("working.rejected.json")).unwrap(), "{ half a show");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_from_a_newer_version_is_set_aside_with_its_reason() {
        let dir = folder("newer");
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(dir.join("session.json"), 2);
        // It would read: every key it has is one this build knows.
        let newer = r#"{"version": 3, "show": ["from the future"]}"#;
        std::fs::write(store.path(), newer).unwrap();
        let Loaded::SetAside(aside) = store.load::<Working>() else { panic!("read a newer version") };
        assert_eq!(aside.reason, Reason::Newer { version: 3, newest: 2 });
        assert_eq!(aside.notice("The session"), "The session was not opened (it was written by a newer version of this app (version 3; this reads up to 2)); it is set aside as session.rejected.json");
        assert_eq!(std::fs::read_to_string(dir.join("session.rejected.json")).unwrap(), newer);
        // The newest version itself, and older ones, are read.
        std::fs::write(store.path(), r#"{"version": 2, "dirty": true}"#).unwrap();
        assert!(read(store.load::<Working>()).dirty);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_document_the_caller_rejects_is_set_aside_too() {
        let dir = folder("rejected");
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(dir.join("working.json"), 1);
        store.save(&Working { show: vec!["address 600".into()], ..Working::default() }).unwrap();
        let Loaded::SetAside(aside) = store.load_with(|_, _| Err::<Working, _>("a fixture is patched past the end of its universe".into())) else { panic!() };
        assert_eq!(aside.reason, Reason::Unreadable("a fixture is patched past the end of its universe".into()));
        assert_eq!(names(&dir), ["working.rejected.json"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_not_an_object_or_has_its_own_version_is_not_kept() {
        let dir = folder("shape");
        let store = Store::new(dir.join("working.json"), 1);
        assert_eq!(store.save(&[1, 2]).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(store.save(&serde_json::json!({"version": 9})).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert!(!store.path().exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_moved_aside_is_not_written_over() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("stuck");
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(dir.join("working.json"), 1);
        std::fs::write(store.path(), "not json").unwrap();
        // Nothing in the folder can be renamed.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let loaded = store.load::<Working>();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let Loaded::SetAside(aside) = loaded else { panic!("used a file that is not JSON") };
        // Root renames regardless: then there is nothing to check here.
        if aside.aside.is_none() {
            assert!(aside.notice("The show").ends_with("it could not be set aside, so nothing will be kept until it is moved"));
            assert!(store.save(&Working::default()).is_err(), "wrote over a file it could not read");
            assert_eq!(std::fs::read_to_string(store.path()).unwrap(), "not json");
            // Once it is out of the way, keeping works again.
            std::fs::rename(store.path(), dir.join("mine.json")).unwrap();
            store.save(&Working::default()).unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_list_from_before_versions_is_handed_to_the_reader_as_version_1() {
        let dir = folder("list");
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(dir.join("bridges.json"), 1);
        std::fs::write(store.path(), " [\"a\", \"b\"]").unwrap();
        let read = store.load_with(|version, bytes| serde_json::from_slice::<Vec<String>>(bytes).map(|list| (version, list)).map_err(|e| e.to_string()));
        assert!(matches!(read, Loaded::Read((1, ref list)) if list == &["a", "b"]), "{read:?}");
        // Read as the document itself, a list is no document: set aside.
        assert!(matches!(store.load::<Working>(), Loaded::SetAside(_)));
        assert_eq!(names(&dir), ["bridges.rejected.json"]);
        // And a file that is not JSON at all is unreadable, list or not.
        std::fs::write(store.path(), "[1, 2").unwrap();
        assert!(matches!(store.load_with(|_, _| Ok(())), Loaded::SetAside(SetAside { reason: Reason::Unreadable(_), .. })));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_private_store_makes_a_file_only_this_user_can_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("private");
        let (open, private) = (Store::new(dir.join("open.json"), 1), Store::new(dir.join("keys.json"), 1).private());
        for store in [&open, &private] {
            store.save(&Working::default()).unwrap();
            store.save(&Working::default()).unwrap();
        }
        let mode = |s: &Store| std::fs::metadata(s.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&private), 0o600);
        // An ordinary store leaves the mode to the system (its umask).
        let _ = mode(&open);
        assert_eq!(names(&dir), ["keys.json", "open.json"], "no temporary file is left");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_document_with_a_version_of_its_own_is_kept_under_another_key() {
        let dir = folder("keyed");
        let store = Store::new(dir.join("par.json"), 2).keyed("kept_as");
        // The document's own version is its own, whatever it holds.
        store.save(&serde_json::json!({"name": "Par", "version": "1.4"})).unwrap();
        let text = std::fs::read_to_string(store.path()).unwrap();
        assert!(text.starts_with("{\n  \"kept_as\": 2,"), "{text}");
        let value = read(store.load::<serde_json::Value>());
        assert_eq!((value["version"].as_str(), value["kept_as"].as_u64()), (Some("1.4"), Some(2)));
        // A file from before, with only its own version, is version 1.
        std::fs::write(store.path(), r#"{"name": "Par", "version": 9}"#).unwrap();
        assert_eq!(read(store.load_with(|version, _| Ok(version))), 1);
        // A newer one is set aside by the store's key, and the store's key is not the document's to write.
        std::fs::write(store.path(), r#"{"kept_as": 3, "name": "Par"}"#).unwrap();
        assert!(matches!(store.load::<serde_json::Value>(), Loaded::SetAside(a) if a.reason == Reason::Newer { version: 3, newest: 2 }));
        assert_eq!(store.save(&serde_json::json!({"kept_as": 1})).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_named_settings_folder_is_used_in_place_of_the_systems() {
        let system = Some(PathBuf::from("/home/someone/.config"));
        assert_eq!(chosen_config_dir(None, system.clone()), system);
        assert_eq!(chosen_config_dir(Some("".into()), system.clone()), system, "set but empty is not a folder");
        assert_eq!(chosen_config_dir(Some("/tmp/run/settings".into()), system), Some(PathBuf::from("/tmp/run/settings")));
        assert_eq!(chosen_config_dir(Some("/tmp/run/settings".into()), None), Some(PathBuf::from("/tmp/run/settings")));
    }
}
