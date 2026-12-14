//! Auto-update dari GitHub Releases: cek versi, unduh exe baru, ganti
//! exe yang sedang jalan (rename), restart. User tidak download manual.

use std::path::PathBuf;
use std::process::{Command, Stdio};

pub const REPO: &str = "mochmaulana347/kebon-live-rust";
pub const ASSET: &str = "tiktok-studio-lite.exe";

#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub version: String,
    pub url: String,
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn parse_ver(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches('v')
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

pub fn is_newer(remote: &str, current: &str) -> bool {
    let (r, c) = (parse_ver(remote), parse_ver(current));
    for i in 0..r.len().max(c.len()) {
        let (a, b) = (r.get(i).copied().unwrap_or(0), c.get(i).copied().unwrap_or(0));
        if a != b {
            return a > b;
        }
    }
    false
}

fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("curl");
    cmd.args(args).stdin(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("curl tidak jalan: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "curl gagal: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(test)]
fn json_str(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let i = json.find(&pat)?;
    let rest = json[i + pat.len()..].trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            '"' => return Some(out),
            _ => out.push(c),
        }
    }
    None
}

/// Cek rilis terbaru. Ok(None) = sudah versi terbaru.
/// Pakai redirect github.com/.../releases/latest (tanpa API, tidak kena
/// rate limit), asset diunduh dari releases/download/<tag>/<asset>.
pub fn check_update() -> Result<Option<UpdateInfo>, String> {
    let latest = format!("https://github.com/{REPO}/releases/latest");
    let head = curl(&["-sI", "--max-time", "20", "-A", "tiktok-studio-lite", &latest])?;
    let head = String::from_utf8_lossy(&head);
    let tag = head.lines()
        .find_map(|l| l.to_lowercase().strip_prefix("location:").map(|_| l[9..].trim().to_string()))
        .and_then(|loc| loc.rsplit('/').next().map(|t| t.to_string()))
        .filter(|t| t.starts_with('v'))
        .ok_or("tidak bisa membaca versi rilis terbaru dari GitHub")?;
    if !is_newer(&tag, current_version()) {
        return Ok(None);
    }
    Ok(Some(UpdateInfo {
        version: tag.trim_start_matches('v').to_string(),
        url: format!("https://github.com/{REPO}/releases/download/{tag}/{ASSET}"),
    }))
}

fn exe_path() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("path exe tidak ketemu: {e}"))
}

/// Hapus sisa exe lama hasil update sebelumnya (best effort).
pub fn cleanup_old() {
    if let Ok(exe) = exe_path() {
        let old = exe.with_extension("old.exe");
        if old.exists() {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// Unduh exe baru, ganti exe sekarang, jalankan versi baru.
/// Caller harus keluar setelah ini sukses (proses baru sudah jalan).
pub fn download_and_restart(info: &UpdateInfo, log: &dyn Fn(String)) -> Result<(), String> {
    let exe = exe_path()?;
    let dir = exe.parent().ok_or("folder exe tidak ketemu")?.to_path_buf();
    let new_path = dir.join("tiktok-studio-lite.new.exe");
    let old_path = exe.with_extension("old.exe");
    log(format!("Mengunduh versi {} ...", info.version));
    curl(&[
        "-sL",
        "--max-time",
        "300",
        "-o",
        &new_path.to_string_lossy(),
        &info.url,
    ])?;
    let bytes = std::fs::read(&new_path).map_err(|e| format!("hasil unduhan tidak terbaca: {e}"))?;
    if bytes.len() < 1_000_000 || &bytes[..2] != b"MZ" {
        let _ = std::fs::remove_file(&new_path);
        return Err(format!(
            "unduhan tidak valid ({} byte), update batal, versi lama tetap jalan",
            bytes.len()
        ));
    }
    log(format!("Unduhan OK ({} MB). Mengganti exe...", bytes.len() / 1_000_000));
    // Exe yang sedang jalan di Windows boleh di-rename, tidak boleh ditimpa.
    let _ = std::fs::remove_file(&old_path);
    std::fs::rename(&exe, &old_path).map_err(|e| format!("gagal memindah exe lama: {e}"))?;
    if let Err(e) = std::fs::rename(&new_path, &exe) {
        let _ = std::fs::rename(&old_path, &exe); // rollback
        return Err(format!("gagal memasang exe baru: {e}"));
    }
    log("Update terpasang. Restart aplikasi...".into());
    Command::new(&exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("exe baru gagal jalan: {e} (buka manual {})", exe.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_compare() {
        assert!(is_newer("v1.4.0", "1.3.0"));
        assert!(is_newer("1.3.1", "1.3.0"));
        assert!(!is_newer("v1.3.0", "1.3.0"));
        assert!(!is_newer("v1.2.9", "1.3.0"));
        assert!(is_newer("v2.0.0", "1.9.9"));
    }
    #[test]
    fn asset_url_parse() {
        let j = r#"{"tag_name":"v9.9.9","assets":[{"browser_download_url":"https://x/other.zip"},{"browser_download_url":"https://x/tiktok-studio-lite.exe"}]}"#;
        assert_eq!(json_str(j, "tag_name").unwrap(), "v9.9.9");
        let mut found = None;
        for chunk in j.split("\"browser_download_url\"").skip(1) {
            if let Some(u) = json_str(&format!("\"browser_download_url\"{chunk}"), "browser_download_url") {
                if u.ends_with(ASSET) { found = Some(u); break; }
            }
        }
        assert_eq!(found.unwrap(), "https://x/tiktok-studio-lite.exe");
    }
}
