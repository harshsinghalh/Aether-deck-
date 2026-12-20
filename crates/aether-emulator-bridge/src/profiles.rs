//! PC-authored profiles only. No session material, media or input traces.
//! Readers open a complete snapshot. Writers serialize compare-and-replace.
use aether_proto::profile::{MAX_BYTES, Profile, valid_package};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

fn store() -> io::Result<Store> {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("Missing an absolute local app data directory."))?;
    Ok(Store(base.join("AetherDeck").join("Profiles")))
}

pub fn load(package: &str) -> io::Result<Option<Profile>> {
    store()?.load(package)
}
pub fn list() -> io::Result<Vec<String>> {
    store()?.list()
}
/// Create a new game profile at revision 1. Never replace an existing game.
pub fn create(profile: &Profile) -> io::Result<Profile> {
    store()?.write(profile, Operation::Create)
}
/// Replace the exact revision that was loaded for editing. Use the returned
/// revision as the basis for later edits.
pub fn save(profile: &Profile) -> io::Result<Profile> {
    store()?.write(profile, Operation::Update)
}

struct Store(PathBuf);

#[derive(Clone, Copy)]
enum Operation {
    Create,
    Update,
}

impl Store {
    fn path(&self, package: &str) -> io::Result<PathBuf> {
        if !valid_package(package) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Invalid Android package.",
            ));
        }
        // Prefix protects Windows device names. The case mask distinguishes
        // packages that differ only by letter case on case-insensitive volumes.
        let mask = package.bytes().fold(0u128, |bits, b| {
            (bits << 1) | u128::from(b.is_ascii_uppercase())
        });
        Ok(self.0.join(format!("app-{package}-{mask:x}.adp")))
    }

    fn read(&self, path: &Path) -> io::Result<Profile> {
        let invalid = || {
            io::Error::new(
                ErrorKind::InvalidData,
                "Invalid or mismatched controls file.",
            )
        };
        if !path.symlink_metadata()?.is_file() {
            return Err(invalid());
        }
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        if size > MAX_BYTES as u64 {
            return Err(invalid());
        }
        let mut buf = [0u8; MAX_BYTES];
        let bytes = &mut buf[..size as usize];
        file.read_exact(bytes)?;
        let profile = Profile::decode(bytes).map_err(|_| invalid())?;
        if self.path(&profile.package)? != path {
            return Err(invalid());
        }
        Ok(profile)
    }

    fn load(&self, package: &str) -> io::Result<Option<Profile>> {
        let path = self.path(package)?;
        match self.read(&path) {
            Ok(profile) if profile.package == package => Ok(Some(profile)),
            Ok(_) => Err(io::Error::new(ErrorKind::InvalidData, "Game mismatch.")),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn list(&self) -> io::Result<Vec<String>> {
        let entries = match fs::read_dir(&self.0) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut packages = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "adp")
                && let Ok(profile) = self.read(&path)
            {
                packages.push(profile.package);
            }
        }
        packages.sort_unstable();
        Ok(packages)
    }

    fn write(&self, profile: &Profile, op: Operation) -> io::Result<Profile> {
        let path = self.path(&profile.package)?;
        profile.encode().map_err(io::Error::other)?;
        if matches!(op, Operation::Create) {
            fs::create_dir_all(&self.0)?;
        }
        // The lock stays on one file across renames. The OS releases the lock
        // on process exit, even after a crash. Busy editors return promptly.
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.0.join("writer.lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        let mut next = profile.clone();
        match (op, self.load(&profile.package)?) {
            (Operation::Create, None) => next.revision = 1,
            (Operation::Create, Some(_)) => {
                return Err(io::Error::new(
                    ErrorKind::AlreadyExists,
                    "Controls exist for this game. Open its profile to edit it.",
                ));
            }
            (Operation::Update, Some(existing)) if existing.revision == profile.revision => {
                next.revision = existing
                    .revision
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("Control revision limit reached."))?;
            }
            _ => {
                return Err(io::Error::other(
                    "The controls changed. Reopen the game profile before saving.",
                ));
            }
        }
        let bytes = next.encode().map_err(io::Error::other)?;
        let pending = self.0.join("writer.pending");
        // The writer lock guarantees any pending file belongs to an
        // interrupted save. Remove the name before creating a fresh file.
        match fs::remove_file(&pending) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut file = File::create_new(&pending)?;
        let result: io::Result<()> = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&pending, path)
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&pending);
            return Err(error);
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn isolated(test: impl FnOnce(&Store) -> io::Result<()>) -> io::Result<()> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = env::temp_dir().join(format!(
            "aether-controls-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root)?;
        let result = test(&Store(root.join("Profiles")));
        fs::remove_dir_all(&root)?;
        result
    }

    #[test]
    fn reads_are_passive_and_packages_stay_independent() -> io::Result<()> {
        isolated(|s| {
            assert!(s.load("com.game")?.is_none());
            assert!(s.list()?.is_empty());
            for invalid in ["../escape", "a\\game.exe", "a.b:stream", "a.b ", "a..b"] {
                assert!(s.write(&Profile::new(invalid), Operation::Create).is_err());
            }
            assert!(!s.0.exists());
            let names = ["CON.game", "com.Game", "com.game"];
            for name in names {
                let p = s.write(&Profile::new(name), Operation::Create)?;
                assert_eq!(s.load(name)?, Some(p));
            }
            assert_eq!(s.list()?, names);
            assert_ne!(
                s.path("com.Game")?.to_string_lossy().to_lowercase(),
                s.path("com.game")?.to_string_lossy().to_lowercase()
            );
            Ok(())
        })
    }

    #[test]
    fn revision_conflict_and_interrupted_write_preserve_old_data() -> io::Result<()> {
        isolated(|s| {
            let mut seed = Profile::new("com.game");
            seed.revision = 8;
            assert!(s.write(&seed, Operation::Update).is_err());
            assert!(!s.0.exists());
            let mut draft = s.write(&seed, Operation::Create)?;
            assert!(s.write(&draft, Operation::Create).is_err());
            assert_eq!(draft.revision, 1);
            fs::write(s.0.join("writer.pending"), [7, 1])?;
            assert_eq!(s.load(&draft.package)?.as_ref(), Some(&draft));
            draft.opacity = 85;
            let applied = s.write(&draft, Operation::Update)?;
            assert_eq!(applied.revision, 2);
            draft.opacity = 70;
            assert!(s.write(&draft, Operation::Update).is_err());
            assert_eq!(s.load(&draft.package)?, Some(applied));
            assert_eq!(s.list()?, ["com.game"]);
            Ok(())
        })
    }

    #[test]
    fn concurrent_writers_cannot_commit_the_same_revision() -> io::Result<()> {
        isolated(|s| {
            let p = s.write(&Profile::new("org.test"), Operation::Create)?;
            let barrier = std::sync::Barrier::new(2);
            let mut other = p.clone();
            other.deadzone = 30;
            std::thread::scope(|scope| -> io::Result<()> {
                let write = |draft: &Profile| {
                    barrier.wait();
                    s.write(draft, Operation::Update)
                };
                let first = scope.spawn(move || write(&p));
                let second = write(&other);
                let first = first
                    .join()
                    .map_err(|_| io::Error::other("Profile worker failed"))?;
                assert_ne!(first.is_ok(), second.is_ok());
                let saved = first.or(second)?;
                assert_eq!(saved.revision, 2);
                assert_eq!(s.load("org.test")?, Some(saved));
                Ok(())
            })
        })
    }

    #[test]
    fn reject_wrong_game_oversize_and_overflow() -> io::Result<()> {
        isolated(|s| {
            let mut a = s.write(&Profile::new("com.one"), Operation::Create)?;
            let other = s.path("com.two")?;
            fs::copy(s.path(&a.package)?, &other)?;
            assert!(s.load("com.two").is_err());
            assert_eq!(s.list()?, ["com.one"]);
            fs::write(&other, [0; MAX_BYTES + 1])?;
            assert!(s.load("com.two").is_err());
            assert!(
                s.write(&Profile::new("com.two"), Operation::Create)
                    .is_err()
            );
            a.revision = u32::MAX;
            fs::write(s.path(&a.package)?, a.encode().map_err(io::Error::other)?)?;
            assert!(s.write(&a, Operation::Update).is_err());
            assert_eq!(s.load("com.one")?, Some(a));
            Ok(())
        })
    }
}
