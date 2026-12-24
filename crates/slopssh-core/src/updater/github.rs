//! Update notification through the GitHub Releases API.
//!
//! This module only reports that a newer release exists. It never downloads
//! release assets: the user gets them from the release page and verifies them
//! there.

use std::time::Duration;

use semver::Version;
use serde::{Deserialize, Serialize};

const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// The fields of a release that the check reads.
#[derive(Debug, Clone, Deserialize)]
pub struct GitHubRelease {
    /// Git tag name (e.g. `"v1.2.3"`).
    pub tag_name: String,
    /// URL to the release page on GitHub.
    #[serde(default)]
    pub html_url: String,
    /// Markdown release notes body.
    #[serde(default)]
    pub body: Option<String>,
    /// Whether this release is a pre-release.
    #[serde(default)]
    pub prerelease: bool,
    /// Whether this release is a draft.
    #[serde(default)]
    pub draft: bool,
}

/// Information about an available application update.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    /// Currently installed version string.
    pub current_version: String,
    /// Latest available version string.
    pub latest_version: String,
    /// Markdown release notes for the update.
    pub release_notes: Option<String>,
    /// URL to view the release on GitHub.
    pub release_url: String,
    /// Whether the latest version is newer than the current one.
    pub is_newer: bool,
}

/// Checks for application updates via the GitHub Releases API.
pub struct UpdateChecker {
    api_base: String,
    repo_owner: String,
    repo_name: String,
    current_version: String,
}

impl UpdateChecker {
    /// Creates a new update checker for the given GitHub repository.
    pub fn new(repo_owner: &str, repo_name: &str, current_version: &str) -> Self {
        Self {
            api_base: "https://api.github.com".to_string(),
            repo_owner: repo_owner.to_string(),
            repo_name: repo_name.to_string(),
            current_version: current_version.to_string(),
        }
    }

    /// Returns the newest release on this build's channel, if it is newer.
    pub async fn check_for_update(&self) -> anyhow::Result<Option<UpdateInfo>> {
        let url = format!(
            "{}/repos/{}/{}/releases?per_page=30",
            self.api_base, self.repo_owner, self.repo_name
        );
        let client = reqwest::Client::builder()
            .user_agent(format!(
                "{}-updater/{}",
                self.repo_name, self.current_version
            ))
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        let mut response = client
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await?;

        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            anyhow::bail!("GitHub API returned status {}", response.status());
        }

        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                anyhow::bail!("GitHub API response is too large");
            }
            body.extend_from_slice(&chunk);
        }
        self.select_update(&body)
    }

    /// Picks the update from a release list. Entries that cannot be understood
    /// are skipped. Pre-releases are offered only to a build on the same
    /// pre-release channel, such as `beta`.
    fn select_update(&self, body: &[u8]) -> anyhow::Result<Option<UpdateInfo>> {
        let entries: Vec<serde_json::Value> = serde_json::from_slice(body)
            .map_err(|error| anyhow::anyhow!("Unexpected response from GitHub: {error}"))?;
        let current = parse_version(&self.current_version).ok_or_else(|| {
            anyhow::anyhow!("Unrecognised current version {}", self.current_version)
        })?;
        let channel = channel(&current);

        let newest = entries
            .into_iter()
            .filter_map(|entry| serde_json::from_value::<GitHubRelease>(entry).ok())
            .filter(|release| !release.draft)
            .filter_map(|release| Some((parse_version(&release.tag_name)?, release)))
            .filter(|(version, release)| {
                let stable = version.pre.is_empty() && !release.prerelease;
                stable || (channel.is_some() && self::channel(version) == channel)
            })
            .max_by(|(a, _), (b, _)| a.cmp_precedence(b));

        let Some((version, release)) = newest.filter(|(v, _)| v.cmp_precedence(&current).is_gt())
        else {
            return Ok(None);
        };

        let releases = format!(
            "https://github.com/{}/{}/releases",
            self.repo_owner, self.repo_name
        );
        // The link is shown to the user, so it must stay on the release pages.
        let release_url = if release.html_url.starts_with(&format!("{releases}/")) {
            release.html_url
        } else {
            releases
        };

        Ok(Some(UpdateInfo {
            current_version: self.current_version.clone(),
            latest_version: version.to_string(),
            release_notes: release.body,
            release_url,
            is_newer: true,
        }))
    }
}

/// The first pre-release identifier, such as `beta` in `1.2.0-beta.3`.
fn channel(version: &Version) -> Option<&str> {
    version
        .pre
        .as_str()
        .split('.')
        .next()
        .filter(|s| !s.is_empty())
}

/// Parses a semantic version with an optional `v` prefix. A missing minor or
/// patch number counts as zero.
fn parse_version(text: &str) -> Option<Version> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let end = text.find(['-', '+']).unwrap_or(text.len());
    let (core, suffix) = text.split_at(end);
    let padding = match core.matches('.').count() {
        0 => ".0.0",
        1 => ".0",
        _ => "",
    };
    Version::parse(&format!("{core}{padding}{suffix}")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn is_version_newer(current: &str, latest: &str) -> bool {
        parse_version(latest)
            .unwrap()
            .cmp_precedence(&parse_version(current).unwrap())
            .is_gt()
    }

    #[test]
    fn test_parse_version_basic() {
        assert_eq!(parse_version("v1.2.3"), Some(Version::new(1, 2, 3)));
    }

    #[test]
    fn test_parse_version_major_only() {
        assert_eq!(parse_version("2"), Some(Version::new(2, 0, 0)));
    }

    #[test]
    fn test_parse_version_with_suffix() {
        assert_eq!(parse_version("1.2.3-beta").unwrap().pre.as_str(), "beta");
        assert_eq!(parse_version("nightly"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
    }

    #[test]
    fn test_is_version_newer_major() {
        assert!(is_version_newer("1.0.0", "2.0.0"));
        assert!(!is_version_newer("2.0.0", "1.0.0"));
    }

    #[test]
    fn test_is_version_newer_minor() {
        assert!(is_version_newer("1.0.0", "1.1.0"));
        assert!(!is_version_newer("1.1.0", "1.0.0"));
    }

    #[test]
    fn test_is_version_newer_patch() {
        assert!(is_version_newer("1.0.0", "1.0.1"));
        assert!(!is_version_newer("1.0.1", "1.0.0"));
        assert!(is_version_newer("1.0.9", "1.0.10"));
    }

    #[test]
    fn test_is_version_newer_equal() {
        assert!(!is_version_newer("1.0.0", "1.0.0"));
        assert!(!is_version_newer("1.0.0", "1.0.0+rebuild"));
    }

    #[test]
    fn test_is_version_newer_shorter() {
        assert!(is_version_newer("1.0", "1.0.1"));
    }

    #[test]
    fn test_update_checker_new() {
        let checker = UpdateChecker::new("owner", "repo", "1.0.0");
        assert_eq!(checker.repo_owner, "owner");
        assert_eq!(checker.repo_name, "repo");
        assert_eq!(checker.current_version, "1.0.0");
    }

    fn release(tag: &str, prerelease: bool, draft: bool) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag,
            "html_url": format!("https://github.com/o/r/releases/tag/{tag}"),
            "prerelease": prerelease,
            "draft": draft,
        })
    }

    fn select(current: &str, releases: &[serde_json::Value]) -> Option<String> {
        UpdateChecker::new("o", "r", current)
            .select_update(&serde_json::to_vec(releases).unwrap())
            .unwrap()
            .map(|info| info.latest_version)
    }

    #[test]
    fn stable_builds_ignore_drafts_and_prereleases() {
        let releases = [
            release("v2.0.0", false, true),
            release("v1.6.0-beta.1", true, false),
            release("v1.5.0", true, false),
            release("v1.4.0-rc.1", false, false),
            release("v1.2.0", false, false),
            release("v1.3.0", false, false),
        ];
        assert_eq!(select("1.0.0", &releases).as_deref(), Some("1.3.0"));
        assert_eq!(select("1.3.0", &releases), None);
    }

    #[test]
    fn prerelease_builds_follow_their_own_channel() {
        let releases = [
            release("v1.6.0-nightly.9", true, false),
            release("v1.6.0-beta.10", true, false),
            release("v1.6.0-beta.2", true, false),
            release("v1.5.0", false, false),
        ];
        assert_eq!(
            select("1.6.0-beta.2", &releases).as_deref(),
            Some("1.6.0-beta.10")
        );
        assert_eq!(select("1.6.0-beta.10", &releases), None);
        // The final release supersedes its own pre-releases.
        assert_eq!(
            select("1.6.0-beta.10", &[release("v1.6.0", false, false)]).as_deref(),
            Some("1.6.0")
        );
    }

    #[test]
    fn malformed_entries_are_skipped_and_foreign_links_replaced() {
        let releases = [
            serde_json::json!(null),
            serde_json::json!({"tag_name": 7}),
            serde_json::json!({"tag_name": "not-a-version"}),
            serde_json::json!({"tag_name": "v1.1.0", "html_url": "https://evil.invalid/x"}),
        ];
        let info = UpdateChecker::new("o", "r", "1.0.0")
            .select_update(&serde_json::to_vec(&releases).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(info.latest_version, "1.1.0");
        assert_eq!(info.release_url, "https://github.com/o/r/releases");
        for body in [&b"{\"message\":\"rate limited\"}"[..], b"<html>", b""] {
            assert!(
                UpdateChecker::new("o", "r", "1.0.0")
                    .select_update(body)
                    .is_err()
            );
        }
    }

    /// Serves one canned HTTP response on loopback.
    async fn serve(response: Vec<u8>) -> UpdateChecker {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 2048];
            let _ = socket.read(&mut request).await;
            let _ = socket.write_all(&response).await;
        });
        let mut checker = UpdateChecker::new("o", "r", "1.0.0");
        checker.api_base = format!("http://{address}");
        checker
    }

    fn http(status: &str, body: &[u8]) -> Vec<u8> {
        let mut response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        response.extend_from_slice(body);
        response
    }

    #[tokio::test]
    async fn http_errors_and_oversized_bodies_are_reported() {
        let list = serde_json::to_vec(&[release("v1.1.0", false, false)]).unwrap();
        let found = serve(http("200 OK", &list)).await.check_for_update().await;
        assert_eq!(found.unwrap().unwrap().latest_version, "1.1.0");

        let missing = serve(http("404 Not Found", b"")).await;
        assert!(missing.check_for_update().await.unwrap().is_none());

        let failing = serve(http("500 Internal Server Error", b"")).await;
        assert!(failing.check_for_update().await.is_err());

        let huge = serve(http("200 OK", &vec![b' '; MAX_RESPONSE_BYTES + 1])).await;
        let error = huge.check_for_update().await.unwrap_err().to_string();
        assert!(error.contains("too large"), "{error}");
    }

    /// GitHub is HTTPS only, so the client must be built with a TLS backend.
    #[tokio::test]
    async fn https_requests_start_a_tls_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.read_u8().await.unwrap()
        });
        let mut checker = UpdateChecker::new("o", "r", "1.0.0");
        checker.api_base = format!("https://{address}");
        assert!(checker.check_for_update().await.is_err());
        let first = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("no TLS client connected")
            .unwrap();
        assert_eq!(first, 0x16, "expected a TLS handshake record");
    }
}
