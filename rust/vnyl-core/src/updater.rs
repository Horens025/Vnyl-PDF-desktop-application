//! Secure GitHub Releases auto-update checker and installer downloader for Vnyl.
//!
//! Fetches release metadata strictly from the official `Horens025/Vnyl-PDF-desktop-application`
//! GitHub repository over HTTPS, verifies semver ordering, downloads `.msi`/`.exe`
//! installers across allowlisted GitHub CDN hosts with SSRF checks, validates magic
//! headers + exact byte length, and stages the installer atomically on disk.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::security;

pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Horens025/Vnyl-PDF-desktop-application/releases/latest";

const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;
const ALLOWED_GITHUB_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

#[derive(Debug, Clone, Serialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub update_available: bool,
    pub release_name: String,
    pub release_notes: String,
    pub release_url: String,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    pub installer_kind: String, // "msi" | "exe" | ""
}

#[derive(Debug, Clone, Deserialize)]
struct GhAsset {
    name: String,
    #[serde(default)]
    size: u64,
    browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let core = cleaned.split(['-', '+']).next()?.trim();
    if core.is_empty() {
        return None;
    }
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub fn validate_github_https_url(raw_url: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(raw_url).map_err(|e| format!("Invalid update URL: {e}"))?;
    if parsed.scheme() != "https" {
        return Err(format!(
            "Refusing non-HTTPS update URL scheme: {}",
            parsed.scheme()
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "Update URL has no host".to_string())?
        .to_ascii_lowercase();
    if !ALLOWED_GITHUB_HOSTS.iter().any(|allowed| host == *allowed) {
        return Err(format!("Disallowed update host: {host}"));
    }
    if host == "github.com"
        && !parsed
            .path()
            .starts_with("/Horens025/Vnyl-PDF-desktop-application/")
    {
        return Err("Disallowed GitHub repository path for update".to_string());
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    let addrs = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for {host}: {e}"))?;
    for addr in addrs {
        if security::is_disallowed_ip(addr.ip()) {
            return Err(format!(
                "Refusing update connection to non-public address {}",
                addr.ip()
            ));
        }
    }
    Ok(parsed)
}

fn build_update_agent(max_redirects: u32) -> ureq::Agent {
    let config = ureq::config::Config::builder()
        .max_redirects(max_redirects)
        .timeout_connect(Some(Duration::from_secs(12)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(180)))
        .build();
    ureq::Agent::new_with_config(config)
}

pub fn check_latest_release(current_version: &str) -> Result<UpdateCheckResult, String> {
    validate_github_https_url(GITHUB_LATEST_RELEASE_API)?;
    let agent = build_update_agent(0);
    let mut resp = agent
        .get(GITHUB_LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", &format!("VnylDesktop/{current_version}"))
        .call()
        .map_err(|e| format!("Update check failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!(
            "GitHub release check returned HTTP {}",
            resp.status().as_u16()
        ));
    }

    let body = resp
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("Failed to read update metadata: {e}"))?;

    let rel: GhRelease =
        serde_json::from_str(&body).map_err(|e| format!("Invalid GitHub release JSON: {e}"))?;

    if rel.draft || rel.prerelease {
        return Ok(UpdateCheckResult {
            current_version: current_version.to_string(),
            latest_version: current_version.to_string(),
            tag_name: rel.tag_name,
            update_available: false,
            release_name: rel.name,
            release_notes: String::new(),
            release_url: rel.html_url,
            asset_name: String::new(),
            asset_url: String::new(),
            asset_size: 0,
            installer_kind: String::new(),
        });
    }

    let latest_version = rel
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();

    // Prefer MSI first (supports silent/passive in-place upgrade via upgradeUuid), fallback to EXE
    let chosen_msi = rel
        .assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().ends_with(".msi"));
    let chosen_exe = rel
        .assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"));

    let (chosen, kind) = if let Some(a) = chosen_msi {
        (Some(a), "msi")
    } else if let Some(a) = chosen_exe {
        (Some(a), "exe")
    } else {
        (None, "")
    };

    let (asset_name, asset_url, asset_size) = if let Some(a) = chosen {
        (a.name.clone(), a.browser_download_url.clone(), a.size)
    } else {
        (String::new(), String::new(), 0)
    };

    let update_available = is_newer_version(current_version, &latest_version) && !asset_url.is_empty();

    Ok(UpdateCheckResult {
        current_version: current_version.to_string(),
        latest_version,
        tag_name: rel.tag_name,
        update_available,
        release_name: rel.name,
        release_notes: rel.body,
        release_url: rel.html_url,
        asset_name,
        asset_url,
        asset_size,
        installer_kind: kind.to_string(),
    })
}

fn verify_installer_magic(path: &Path, kind: &str) -> Result<(), String> {
    let mut f = File::open(path).map_err(|e| format!("Failed to inspect downloaded installer: {e}"))?;
    let mut header = [0u8; 8];
    let n = f
        .read(&mut header)
        .map_err(|e| format!("Failed to read installer header: {e}"))?;
    if n < 2 {
        return Err("Downloaded installer is empty or truncated".to_string());
    }
    match kind {
        "msi" => {
            // Compound Binary File header: D0 CF 11 E0 A1 B1 1A E1
            const MSI_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
            if n < 8 || header != MSI_MAGIC {
                return Err("Downloaded .msi file failed header verification".to_string());
            }
        }
        "exe" => {
            if header[0] != b'M' || header[1] != b'Z' {
                return Err("Downloaded .exe file failed PE header verification".to_string());
            }
        }
        _ => return Err(format!("Unsupported installer kind: {kind}")),
    }
    Ok(())
}

pub fn updates_cache_dir() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("TEMP"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("Vnyl").join("updates");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create updates directory: {e}"))?;
    Ok(dir)
}

pub fn download_verified_installer(
    asset_url: &str,
    asset_name: &str,
    expected_size: u64,
    installer_kind: &str,
) -> Result<String, String> {
    let clean_name = Path::new(asset_name)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        })
        .ok_or_else(|| format!("Unsafe installer filename: {asset_name}"))?;

    let dir = updates_cache_dir()?;
    let dest_path = dir.join(clean_name);

    // Reuse already-verified cached installer if exact size & header match
    if dest_path.is_file() {
        let len_ok = expected_size == 0
            || fs::metadata(&dest_path)
                .map(|m| m.len() == expected_size)
                .unwrap_or(false);
        if len_ok && verify_installer_magic(&dest_path, installer_kind).is_ok() {
            return Ok(dest_path.to_string_lossy().into_owned());
        }
        let _ = fs::remove_file(&dest_path);
    }

    // Manually step redirects so every intermediate host (e.g., github.com -> release-assets.githubusercontent.com)
    // is checked against our GitHub HTTPS host allowlist and public IP guard.
    let agent = build_update_agent(0);
    let mut current_url = asset_url.to_string();
    let mut resp_opt = None;

    for _hop in 0..6 {
        validate_github_https_url(&current_url)?;
        let resp = agent
            .get(&current_url)
            .header("User-Agent", "VnylUpdater/1.0")
            .call()
            .map_err(|e| format!("Failed downloading update: {e}"))?;
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("Redirect HTTP {status} missing Location header"))?;
            let base = url::Url::parse(&current_url).map_err(|e| e.to_string())?;
            let next = base
                .join(loc)
                .map_err(|e| format!("Invalid redirect URL: {e}"))?;
            current_url = next.to_string();
            continue;
        }
        if !resp.status().is_success() {
            return Err(format!("Installer download failed with HTTP {status}"));
        }
        resp_opt = Some(resp);
        break;
    }

    let mut resp = resp_opt.ok_or_else(|| "Too many redirects downloading update".to_string())?;
    let part_path = dir.join(format!("{clean_name}.part"));
    let _ = fs::remove_file(&part_path);

    let mut reader = resp.body_mut().as_reader();
    let mut out = File::create(&part_path)
        .map_err(|e| format!("Could not create temp update file: {e}"))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Download read interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_INSTALLER_BYTES {
            drop(out);
            let _ = fs::remove_file(&part_path);
            return Err("Downloaded installer exceeds 512 MiB limit".to_string());
        }
        out.write_all(&buf[..n])
            .map_err(|e| format!("Disk write error during update: {e}"))?;
    }
    out.flush()
        .map_err(|e| format!("Disk flush error during update: {e}"))?;
    drop(out);

    if expected_size > 0 && total != expected_size {
        let _ = fs::remove_file(&part_path);
        return Err(format!(
            "Downloaded size mismatch: expected {expected_size} bytes, got {total}"
        ));
    }

    if let Err(e) = verify_installer_magic(&part_path, installer_kind) {
        let _ = fs::remove_file(&part_path);
        return Err(e);
    }

    if dest_path.exists() {
        let _ = fs::remove_file(&dest_path);
    }
    fs::rename(&part_path, &dest_path)
        .map_err(|e| format!("Failed to finalize downloaded installer: {e}"))?;

    Ok(dest_path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_handles_v_prefix_and_multidigit() {
        assert!(is_newer_version("0.9.2", "v0.9.3"));
        assert!(is_newer_version("0.9.2", "0.10.0"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(!is_newer_version("0.9.3", "v0.9.3"));
        assert!(!is_newer_version("0.9.3", "v0.9.2"));
    }

    #[test]
    fn rejects_disallowed_hosts_and_plain_http() {
        assert!(validate_github_https_url("http://api.github.com/repos/a/b").is_err());
        assert!(validate_github_https_url("https://evil.example.com/Vnyl.msi").is_err());
        assert!(
            validate_github_https_url("https://github.com/someone-else/repo/releases/download/v1/a.msi")
                .is_err()
        );
    }
}
