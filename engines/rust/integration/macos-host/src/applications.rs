use crate::identity;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub(crate) const DESKTOP: i32 = 1;
const MAX_APPS: usize = 64;
const MAX_PATH_BYTES: usize = 4096;
const MAX_CATALOG_BYTES: usize = 2 * 1024 * 1024;
const OPEN_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Application {
    pub id: i32,
    pub name: String,
    path: Option<PathBuf>,
    desktop: bool,
}

impl Application {
    pub(crate) fn desktop() -> Self {
        Self {
            id: DESKTOP,
            name: "Desktop".into(),
            path: None,
            desktop: true,
        }
    }

    fn open_command(&self) -> Result<Option<Command>> {
        let Some(path) = &self.path else {
            return Ok(None);
        };
        let application = canonical_bundle(path)?;
        ensure!(
            &application == path,
            "Published application location changed"
        );
        let mut command = Command::new("/usr/bin/open");
        command.arg(application);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Ok(Some(command))
    }

    pub(crate) fn open(&self, stop: &AtomicBool) -> Result<()> {
        let Some(mut command) = self.open_command()? else {
            return Ok(());
        };
        ensure!(
            !stop.load(Ordering::Acquire),
            "Session ended before application launch"
        );
        let mut child = command
            .spawn()
            .context("Unable to start macOS application launcher")?;
        let deadline = Instant::now() + OPEN_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(_)) => bail!("macOS could not open the published application"),
                Ok(None) if Instant::now() < deadline && !stop.load(Ordering::Acquire) => {
                    thread::sleep(Duration::from_millis(10));
                }
                result => {
                    // This owns just the short-lived LaunchServices command.
                    // The desktop application itself belongs to the signed-in user.
                    let _ = child.kill();
                    let _ = child.wait();
                    result.context("Unable to read macOS application launch status")?;
                    bail!("The macOS application launch did not complete");
                }
            }
        }
    }
}

#[derive(Deserialize, Serialize)]
struct StoredApplication {
    id: i32,
    name: String,
    path: PathBuf,
}

impl From<StoredApplication> for Application {
    fn from(value: StoredApplication) -> Self {
        Self {
            id: value.id,
            name: value.name,
            path: Some(value.path),
            desktop: false,
        }
    }
}

#[derive(Deserialize, Serialize)]
struct PublishedApps {
    next_id: i32,
    applications: Vec<StoredApplication>,
}

impl Default for PublishedApps {
    fn default() -> Self {
        Self {
            next_id: DESKTOP + 1,
            applications: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    name: String,
    path: PathBuf,
}

pub(crate) struct Catalog {
    file: PathBuf,
}

impl Catalog {
    pub(crate) fn new(profile: &Path) -> Self {
        Self {
            file: profile.join("published-apps-v1.json"),
        }
    }

    pub(crate) fn list(&self) -> Result<Vec<Application>> {
        let state = self.load()?;
        Ok(std::iter::once(Application::desktop())
            .chain(state.applications.into_iter().map(Application::from))
            .collect())
    }

    pub(crate) fn application(&self, id: i32) -> Result<Option<Application>> {
        if id == DESKTOP {
            return Ok(Some(Application::desktop()));
        }
        Ok(self
            .load()?
            .applications
            .into_iter()
            .find(|app| app.id == id)
            .map(Into::into))
    }

    pub(crate) fn publish(&self, body: &str) -> Result<Vec<Application>> {
        ensure!(
            body.len() <= 16_384,
            "Published application request too large"
        );
        let request: Publish =
            serde_json::from_str(body).context("Invalid published application request")?;
        let name = request.name.trim();
        ensure!(
            valid_name(name),
            "Enter a name with 1 to 80 printable characters"
        );
        let path = canonical_bundle(&request.path)?;
        let name_key = name.to_lowercase();
        let mut state = self.load()?;
        ensure!(
            state.applications.len() < MAX_APPS,
            "Too many published applications"
        );
        ensure!(
            name_key != "desktop"
                && state
                    .applications
                    .iter()
                    .all(|app| app.name.to_lowercase() != name_key),
            "An application with that name is already published"
        );
        ensure!(
            state.applications.iter().all(|app| app.path != path),
            "This application is already published"
        );

        let id = state.next_id;
        state.next_id = id
            .checked_add(1)
            .context("Published application IDs are exhausted")?;
        state.applications.push(StoredApplication {
            id,
            name: name.to_owned(),
            path,
        });
        self.save(&state)?;
        self.list()
    }

    pub(crate) fn unpublish(&self, id: i32) -> Result<Vec<Application>> {
        ensure!(id != DESKTOP, "The built-in Desktop cannot be removed");
        let mut state = self.load()?;
        let position = state
            .applications
            .iter()
            .position(|app| app.id == id)
            .context("Application is no longer published")?;
        state.applications.remove(position);
        self.save(&state)?;
        self.list()
    }

    fn load(&self) -> Result<PublishedApps> {
        let file = match File::open(&self.file) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(PublishedApps::default())
            }
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take((MAX_CATALOG_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_CATALOG_BYTES,
            "Published application catalog is too large"
        );
        let state: PublishedApps =
            serde_json::from_slice(&bytes).context("Invalid published application catalog")?;
        let mut ids = HashSet::new();
        let mut names = HashSet::from(["desktop".to_string()]);
        let mut paths = HashSet::new();
        ensure!(
            state.next_id > DESKTOP
                && state.applications.len() <= MAX_APPS
                && state.applications.iter().all(|app| {
                    app.id > DESKTOP
                        && app.id < state.next_id
                        && ids.insert(app.id)
                        && valid_name(&app.name)
                        && names.insert(app.name.to_lowercase())
                        && valid_bundle_path(&app.path)
                        && paths.insert(&app.path)
                }),
            "Invalid published application catalog"
        );
        Ok(state)
    }

    fn save(&self, state: &PublishedApps) -> Result<()> {
        identity::save(&self.file, &serde_json::to_value(state)?)
    }
}

fn valid_name(name: &str) -> bool {
    (1..=80).contains(&name.chars().count())
        && !name
            .chars()
            .any(|character| character.is_control() || matches!(character, '\u{FFFE}' | '\u{FFFF}'))
}

fn valid_bundle_path(path: &Path) -> bool {
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|name| name.len() <= MAX_PATH_BYTES && !name.contains('\0'))
        && path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case("app"))
}

fn canonical_bundle(path: &Path) -> Result<PathBuf> {
    ensure!(
        valid_bundle_path(path),
        "Choose an absolute macOS .app bundle path"
    );
    let canonical = fs::canonicalize(path).context("Published application is unavailable")?;
    ensure!(
        valid_bundle_path(&canonical)
            && canonical.is_dir()
            && canonical.join("Contents/Info.plist").is_file(),
        "Choose a valid macOS .app bundle"
    );
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn app_bundle(path: &Path, name: &str) -> PathBuf {
        let bundle = path.join(name).with_extension("app");
        fs::create_dir_all(bundle.join("Contents")).unwrap();
        fs::write(bundle.join("Contents/Info.plist"), b"fixture").unwrap();
        bundle
    }

    #[test]
    fn private_catalog_persists_distinct_ids_and_keeps_desktop() {
        let profile = tempfile::tempdir().unwrap();
        let catalog = Catalog::new(profile.path());
        assert_eq!(catalog.list().unwrap()[0].id, DESKTOP);
        assert!(catalog.unpublish(DESKTOP).is_err());

        let path = app_bundle(profile.path(), "Example with spaces");
        let request = |name: &str| json!({"name": name, "path": path}).to_string();
        let apps = catalog.publish(&request("  Editor  ")).unwrap();
        assert_eq!(apps[1].name, "Editor");
        let id = apps[1].id;
        assert!(catalog.publish(&request("editor")).is_err());
        assert!(catalog.publish(&request("Another name")).is_err());
        assert!(catalog.publish(&request("Desktop")).is_err());

        let reopened = Catalog::new(profile.path());
        let app = reopened.application(id).unwrap().unwrap();
        let command = app.open_command().unwrap().unwrap();
        assert_eq!(command.get_program(), "/usr/bin/open");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [path.canonicalize().unwrap().as_os_str()]
        );
        assert_eq!(reopened.unpublish(id).unwrap().len(), 1);
        assert!(catalog.application(id).unwrap().is_none());
        assert!(catalog.publish(&request("Re-published")).unwrap()[1].id > id);
    }

    #[test]
    fn publication_rejects_bad_paths_and_removed_bundles_do_not_open() {
        let profile = tempfile::tempdir().unwrap();
        let catalog = Catalog::new(profile.path());
        assert!(catalog
            .publish(r#"{"name":"Editor","path":"Relative.app"}"#)
            .is_err());
        let path = app_bundle(profile.path(), "Editor");
        assert!(catalog
            .publish(&json!({"name":"bad\nname","path":path}).to_string())
            .is_err());
        assert!(catalog
            .publish(&json!({"name":"bad\u{FFFE}name","path":path}).to_string())
            .is_err());
        let app = catalog
            .publish(&json!({"name":"Editor","path":path}).to_string())
            .unwrap()
            .remove(1);
        fs::rename(&path, path.with_extension("moved")).unwrap();
        assert!(app.open_command().is_err());
        assert_eq!(catalog.list().unwrap().len(), 2);
    }
}
