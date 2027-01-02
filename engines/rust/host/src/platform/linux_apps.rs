//! Linux profile settings and the local streaming application allowlist.
use super::{app_id, escape_xml, PortableHost};
use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::{Command, Stdio},
};

fn profile_text(path: &Path) -> io::Result<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.mode() & 0o022 != 0
        || (meta.uid() != unsafe { libc::geteuid() } && meta.uid() != 0)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut content = String::new();
    file.take(1_048_577).read_to_string(&mut content)?;
    if content.len() > 1_048_576 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(content)
}

pub(super) fn setting(profile: &Path, key: &str) -> Option<String> {
    let raw = match profile_text(&profile.join("host.conf")) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            profile_text(&profile.join("sunshine.conf")).ok()?
        }
        Err(_) => return None,
    };
    raw.trim_start_matches('\u{feff}')
        .lines()
        .rev()
        .find_map(|line| {
            let (k, value) = line.split_once('=')?;
            (k.trim() == key).then(|| value.trim().to_owned())
        })
}

pub(super) fn takeover_allowed(profile: &Path, query: &super::Query) -> bool {
    query
        .get("replacesession")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        && setting(profile, "allow_session_takeover").as_deref() == Some("on")
}

#[derive(Clone)]
pub(super) struct App {
    pub id: i32,
    name: String,
    args: Vec<String>,
}

impl App {
    pub fn desktop() -> Self {
        Self {
            id: PortableHost::desktop_id(),
            name: "Desktop".into(),
            args: Vec::new(),
        }
    }

    // Only a local catalog entry may supply argv. Never expand a shell or use
    // client-provided paths, names or arguments. Reap children on exit.
    pub fn start(&self) -> io::Result<()> {
        let Some((command, args)) = self.args.split_first() else {
            return Ok(());
        };
        let mut child = Command::new(command)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

#[derive(serde::Deserialize)]
struct Catalog {
    apps: Vec<Entry>,
}

#[derive(serde::Deserialize)]
struct Entry {
    name: String,
    #[serde(default)]
    cmd: Option<String>,
}

pub(super) fn apps(profile: &Path) -> Vec<App> {
    let Some(catalog) = profile_text(&profile.join("apps.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<Catalog>(&raw).ok())
    else {
        return vec![App::desktop()];
    };
    let mut used = HashSet::new();
    let mut out = Vec::new();
    for (index, entry) in catalog.apps.into_iter().take(256).enumerate() {
        let name = entry.name.trim();
        if name.is_empty() || name.len() > 512 || name.chars().any(char::is_control) {
            continue;
        }
        let cmd = entry.cmd.as_deref().unwrap_or_default().trim();
        if cmd.contains(['\r', '\n', '\0']) {
            continue;
        }
        let Some(args) = shlex::split(cmd) else {
            continue;
        };
        let Some(id) = app_id::application_ids(name.as_bytes(), index as i32)
            .into_iter()
            .find(|&id| id > 0 && used.insert(id))
        else {
            continue;
        };
        out.push(App {
            id,
            name: name.to_owned(),
            args,
        });
    }
    if out.is_empty() {
        out.push(App::desktop());
    }
    out
}

pub(super) fn xml(profile: &Path) -> String {
    let mut xml =
        String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\">");
    for app in apps(profile) {
        xml.push_str(&format!(
            "<App><IsHdrSupported>0</IsHdrSupported><AppTitle>{}</AppTitle><ID>{}</ID></App>",
            escape_xml(&app.name),
            app.id
        ));
    }
    xml.push_str("</root>");
    xml
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn write_profile(path: &Path, value: &str) {
        fs::write(path, value).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn takeover_requires_local_consent_and_an_explicit_request() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path();
        let (_, request) = super::super::parse_query("/launch?replacesession=1");
        assert!(!takeover_allowed(profile, &request));
        write_profile(&profile.join("host.conf"), "allow_session_takeover = on\n");
        assert!(!takeover_allowed(profile, &Default::default()));
        assert!(takeover_allowed(profile, &request));
        fs::set_permissions(profile.join("host.conf"), fs::Permissions::from_mode(0o666)).unwrap();
        assert!(!takeover_allowed(profile, &request));
        write_profile(&profile.join("host.conf"), "allow_session_takeover = off\n");
        assert!(!takeover_allowed(profile, &request));
    }

    #[test]
    fn catalog_escapes_markup_and_preserves_literal_arguments_and_ids() {
        let dir = tempfile::tempdir().unwrap();
        write_profile(
            &dir.path().join("apps.json"),
            r#"{"apps":[{"name":"Desktop"},{"name":"A<&>","cmd":"tool 'two words' '$HOME'"},{"name":"A<&>"},{"name":"bad","cmd":"tool '"}]}"#,
        );
        let list = apps(dir.path());
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].id, PortableHost::desktop_id());
        assert_ne!(list[1].id, list[2].id);
        assert_eq!(list[1].args, ["tool", "two words", "$HOME"]);
        assert!(xml(dir.path()).contains("A&lt;&amp;&gt;"));
    }
}
