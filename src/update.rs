//! Auto-update dari GitHub Releases: cek versi, unduh exe baru, ganti
//! exe yang sedang jalan (rename), restart. User tidak download manual.

use std::path::{Path, PathBuf};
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

fn run_capture(program: &Path, args: &[String]) -> Result<std::process::Output, String> {
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.output().map_err(|e| format!("{} tidak bisa dijalankan: {e}", program.display()))
}

fn failure_text(name: &str, out: &std::process::Output) -> String {
    let code = out.status.code().map(|c| c.to_string()).unwrap_or_else(|| "tanpa kode".into());
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let detail = if !stderr.is_empty() { stderr } else if !stdout.is_empty() { stdout } else { "tidak ada pesan error dari program".into() };
    format!("{name} gagal (exit {code}): {detail}")
}

fn system32_file(name: &str) -> Option<PathBuf> {
    std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join(name)).filter(|p| p.exists())
}

fn curl_candidates() -> Vec<PathBuf> {
    if let Some(p) = system32_file("curl.exe") { return vec![p]; }
    vec![PathBuf::from("curl.exe"), PathBuf::from("curl")]
}

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) tiktok-studio-lite-updater";

fn curl_head(url: &str) -> Result<Vec<u8>, String> {
    let mut errors = Vec::new();
    for exe in curl_candidates() {
        let args: Vec<String> = ["-sS", "-I", "--connect-timeout", "10", "--max-time", "20", "-A", USER_AGENT, url]
            .iter().map(|s| s.to_string()).collect();
        match run_capture(&exe, &args) {
            Ok(out) if out.status.success() => return Ok(out.stdout),
            Ok(out) => errors.push(failure_text(&exe.display().to_string(), &out)),
            Err(e) => errors.push(e),
        }
    }
    Err(errors.join(" | "))
}

fn valid_exe(path: &Path) -> Result<usize, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("hasil unduhan tidak terbaca: {e}"))?;
    if bytes.len() < 1_000_000 || &bytes[..2] != b"MZ" {
        return Err(format!("unduhan tidak valid ({} byte, bukan exe utuh)", bytes.len()));
    }
    Ok(bytes.len())
}

fn ps_quote(s: &str) -> String { s.replace('\'', "''") }

fn download_with_fallbacks(url: &str, dest: &Path, log: &dyn Fn(String)) -> Result<usize, String> {
    let mut errors: Vec<String> = Vec::new();
    // 1) curl bawaan Windows dari System32 dulu, bukan mengandalkan PATH.
    // -S wajib: -s saja menelan pesan error sehingga log lama kosong.
    for exe in curl_candidates() {
        let _ = std::fs::remove_file(dest);
        let args: Vec<String> = [
            "-fL", "-S", "--retry", "3", "--retry-delay", "2",
            "--connect-timeout", "20", "--max-time", "300",
            "-A", USER_AGENT, "-o", &dest.to_string_lossy(), url,
        ].iter().map(|s| s.to_string()).collect();
        match run_capture(&exe, &args) {
            Ok(out) if out.status.success() => match valid_exe(dest) {
                Ok(n) => return Ok(n),
                Err(e) => errors.push(format!("{}: {e}", exe.display())),
            },
            Ok(out) => errors.push(failure_text(&exe.display().to_string(), &out)),
            Err(e) => errors.push(e),
        }
        if exe.file_name().map(|n| n == "curl.exe").unwrap_or(false) && exe.is_absolute() {
            log("curl System32 gagal, mencoba jalur unduh lain...".into());
        }
    }
    // 2) PowerShell Invoke-WebRequest (WinHTTP/.NET, TLS 1.2 eksplisit).
    #[cfg(windows)]
    {
        let ps = std::env::var_os("SystemRoot")
            .map(|r| PathBuf::from(r).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
            .filter(|p| p.exists())
            .unwrap_or_else(|| PathBuf::from("powershell.exe"));
        let script = format!(
            "$ErrorActionPreference='Stop'; [Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -UseBasicParsing -Uri '{}' -OutFile '{}' -Headers @{{'User-Agent'='{}'}}",
            ps_quote(url), ps_quote(&dest.to_string_lossy()), USER_AGENT
        );
        let _ = std::fs::remove_file(dest);
        let args: Vec<String> = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script]
            .iter().map(|s| s.to_string()).collect();
        match run_capture(&ps, &args) {
            Ok(out) if out.status.success() => match valid_exe(dest) {
                Ok(n) => return Ok(n),
                Err(e) => errors.push(format!("PowerShell: {e}")),
            },
            Ok(out) => errors.push(failure_text("PowerShell", &out)),
            Err(e) => errors.push(e),
        }
        // 3) certutil sebagai jalan terakhir bawaan Windows.
        if let Some(certutil) = system32_file("certutil.exe") {
            let _ = std::fs::remove_file(dest);
            let args: Vec<String> = ["-urlcache", "-split", "-f", url, &dest.to_string_lossy()]
                .iter().map(|s| s.to_string()).collect();
            match run_capture(&certutil, &args) {
                Ok(out) if out.status.success() => match valid_exe(dest) {
                    Ok(n) => return Ok(n),
                    Err(e) => errors.push(format!("certutil: {e}")),
                },
                Ok(out) => errors.push(failure_text("certutil", &out)),
                Err(e) => errors.push(e),
            }
        }
    }
    Err(format!("semua jalur unduh gagal: {}", errors.join(" | ")))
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
    let head = curl_head(&latest)?;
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
    // Unduh ke TEMP dulu: folder exe bisa tidak writable (mis. Program Files),
    // dan kegagalan tulis di sana dulu tampil sebagai "curl gagal:" kosong.
    let tmp_path = std::env::temp_dir().join(format!("tiktok-studio-lite-update-{}.exe", std::process::id()));
    let size = download_with_fallbacks(&info.url, &tmp_path, log)?;
    let _ = std::fs::remove_file(&new_path);
    std::fs::copy(&tmp_path, &new_path).map_err(|e| format!(
        "unduhan OK tapi tidak bisa menulis ke folder aplikasi {}: {e}. Pindahkan folder aplikasi ke Downloads/Desktop lalu coba lagi",
        dir.display()
    ))?;
    let _ = std::fs::remove_file(&tmp_path);
    log(format!("Unduhan OK ({} MB). Mengganti exe...", size / 1_000_000));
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
    fn failure_text_includes_code() {
        let out = std::process::Output {
            status: {
                #[cfg(unix)] { use std::os::unix::process::ExitStatusExt; std::process::ExitStatus::from_raw(23 << 8) }
                #[cfg(windows)] { use std::os::windows::process::ExitStatusExt; std::process::ExitStatus::from_raw(23) }
            },
            stdout: Vec::new(), stderr: b"curl: (23) Failure writing output".to_vec(),
        };
        let t = failure_text("curl.exe", &out);
        assert!(t.contains("exit 23"), "{t}");
        assert!(t.contains("Failure writing"), "{t}");
    }
    #[test]
    fn ps_quote_escapes() { assert_eq!(ps_quote("a'b"), "a''b"); }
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
