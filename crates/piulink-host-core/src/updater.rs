//! Pure-Rust GitHub release version comparison & update check metadata.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub build: u64,
    pub pre_release: Option<String>,
}

impl SemVer {
    /// Parses version strings such as `v0.13.4`, `0.13.4`, `1.2.3.4`, `1.2.3-beta.1`.
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim().trim_start_matches(['v', 'V']);
        if trimmed.is_empty() {
            bail!("Empty version string.");
        }
        let (core, pre_release) = match trimmed.split_once('-') {
            Some((c, pre)) => (c, Some(pre.trim().to_string()).filter(|s| !s.is_empty())),
            None => (trimmed, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if !(2..=4).contains(&parts.len()) {
            bail!("Invalid version format: {raw}");
        }
        let major = parts[0].parse::<u64>()?;
        let minor = parts[1].parse::<u64>()?;
        let patch = parts.get(2).map(|p| p.parse::<u64>()).transpose()?.unwrap_or(0);
        let build = parts.get(3).map(|p| p.parse::<u64>()).transpose()?.unwrap_or(0);
        Ok(Self {
            major,
            minor,
            patch,
            build,
            pre_release,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch, self.build)
            .cmp(&(other.major, other.minor, other.patch, other.build))
            .then_with(|| match (&self.pre_release, &other.pre_release) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater, // stable > pre-release
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => cmp_prerelease(a, b),
            })
    }
}

/// SemVer 2.0.0 §11.4 pre-release identifier precedence comparison.
fn cmp_prerelease(a: &str, b: &str) -> Ordering {
    let mut a_parts = a.split('.');
    let mut b_parts = b.split('.');
    loop {
        match (a_parts.next(), b_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(pa), Some(pb)) => {
                let a_num = !pa.is_empty() && pa.bytes().all(|c| c.is_ascii_digit());
                let b_num = !pb.is_empty() && pb.bytes().all(|c| c.is_ascii_digit());
                let ord = match (a_num, b_num) {
                    (true, true) => {
                        let na = pa.parse::<u128>();
                        let nb = pb.parse::<u128>();
                        match (na, nb) {
                            (Ok(x), Ok(y)) => x.cmp(&y),
                            _ => pa.len().cmp(&pb.len()).then_with(|| pa.cmp(pb)),
                        }
                    }
                    // Numeric identifiers always have lower precedence than non-numeric.
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => pa.cmp(pb),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubReleasePayload {
    pub tag_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<GitHubReleaseAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckMetadata {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub prerelease: bool,
    pub release_url: String,
    pub installer_asset_name: Option<String>,
    pub installer_download_url: Option<String>,
    pub notes_preview: String,
}

/// Returns `true` if `candidate` is strictly newer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> Result<bool> {
    let cur = SemVer::parse(current)?;
    let cand = SemVer::parse(candidate)?;
    Ok(cand > cur)
}

/// Evaluates a GitHub Releases API JSON payload against `current_version`.
pub fn evaluate_github_release(
    current_version: &str,
    release_json: &str,
    preferred_asset_hint: &str,
) -> Result<UpdateCheckMetadata> {
    let payload: GitHubReleasePayload = serde_json::from_str(release_json)?;
    if !payload.html_url.is_empty() && !is_https_url(&payload.html_url) {
        bail!("Release URL must use https://.");
    }
    let update_available = is_newer_version(current_version, &payload.tag_name)?;
    let hint_lower = preferred_asset_hint.to_ascii_lowercase();

    let matched_asset = payload
        .assets
        .iter()
        .find(|a| {
            let n = a.name.to_ascii_lowercase();
            !hint_lower.is_empty() && n.contains(&hint_lower)
        })
        .or_else(|| {
            payload.assets.iter().find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.ends_with(".exe") || n.ends_with(".msi")
            })
        });

    if let Some(asset) = matched_asset {
        if !is_https_url(&asset.browser_download_url) {
            bail!("Installer download URL must use https://.");
        }
    }

    let notes_preview: String = payload.body.chars().take(400).collect();

    Ok(UpdateCheckMetadata {
        current_version: current_version.trim().trim_start_matches(['v', 'V']).to_string(),
        latest_version: payload
            .tag_name
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_string(),
        update_available,
        prerelease: payload.prerelease,
        release_url: payload.html_url,
        installer_asset_name: matched_asset.map(|a| a.name.clone()),
        installer_download_url: matched_asset.map(|a| a.browser_download_url.clone()),
        notes_preview,
    })
}

fn is_https_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.len() > "https://".len()
        && trimmed[..8].eq_ignore_ascii_case("https://")
        && !trimmed.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_and_github_release_evaluation() {
        assert!(is_newer_version("0.13.4", "v0.14.0").unwrap());
        assert!(!is_newer_version("0.14.0", "v0.14.0").unwrap());
        assert!(!is_newer_version("0.14.0", "v0.14.0-rc.1").unwrap());
        assert!(is_newer_version("0.14.0-rc.1", "v0.14.0").unwrap());
        assert!(is_newer_version("1.2.3.0", "1.2.3.1").unwrap());
        assert!(SemVer::parse("bad").is_err());

        let json = r#"{
            "tag_name": "v0.15.0",
            "name": "PiuLink v0.15.0",
            "html_url": "https://github.com/atipiu/PiuLink/releases/tag/v0.15.0",
            "body": "Full Rust Windows Host and Client",
            "prerelease": false,
            "assets": [
                {
                    "name": "PiuLink-0.15.0-windows-arm64.exe",
                    "browser_download_url": "https://example.invalid/arm64.exe",
                    "size": 1024
                },
                {
                    "name": "PiuLink-0.15.0-windows-x64.exe",
                    "browser_download_url": "https://example.invalid/x64.exe",
                    "size": 2048
                }
            ]
        }"#;
        let meta = evaluate_github_release("0.14.2", json, "windows-x64").unwrap();
        assert!(meta.update_available);
        assert_eq!(meta.latest_version, "0.15.0");
        assert_eq!(
            meta.installer_asset_name.as_deref(),
            Some("PiuLink-0.15.0-windows-x64.exe")
        );
        assert_eq!(
            meta.installer_download_url.as_deref(),
            Some("https://example.invalid/x64.exe")
        );

        // SemVer 2.0 numeric pre-release ordering: beta.2 < beta.11 and numeric < non-numeric
        assert!(is_newer_version("1.0.0-beta.2", "1.0.0-beta.11").unwrap());
        assert!(!is_newer_version("1.0.0-beta.11", "1.0.0-beta.2").unwrap());
        assert!(is_newer_version("1.0.0-alpha.1", "1.0.0-alpha.beta").unwrap());
        assert!(is_newer_version("1.0.0-alpha", "1.0.0-alpha.1").unwrap());

        // Reject insecure http:// release or asset URLs
        let insecure_release = r#"{
            "tag_name": "v0.15.0",
            "html_url": "http://example.invalid/release",
            "assets": []
        }"#;
        assert!(evaluate_github_release("0.14.0", insecure_release, "x64").is_err());

        let insecure_asset = r#"{
            "tag_name": "v0.15.0",
            "html_url": "https://example.invalid/release",
            "assets": [{
                "name": "PiuLink-0.15.0-windows-x64.exe",
                "browser_download_url": "http://example.invalid/x64.exe",
                "size": 1024
            }]
        }"#;
        assert!(evaluate_github_release("0.14.0", insecure_asset, "windows-x64").is_err());
    }
}
