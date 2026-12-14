//! Pencarian ffmpeg yang benar-benar mencari, bukan cuma sebelah exe.
//!
//! Urutan: path manual di config -> env FFMPEG_PATH/FFMPEG -> sebelah exe
//! (+ subfolder bin/ffmpeg) -> folder induk exe -> folder kerja -> PATH ->
//! lokasi umum Windows (C:\ffmpeg, scoop, chocolatey, winget) -> pindai
//! terbatas Downloads/Desktop/Documents (ffmpeg user sering nyangkut di
//! folder unduhan lain, mis. Downloads\Compressed\segment-zero-demo).
//! Kandidat divalidasi dengan menjalankan `ffmpeg -version`; yang ada tapi
//! rusak/DLL hilang dilewati dan alasannya dicatat. Hasil di-cache supaya
//! preview tiap 2 detik tidak memindai ulang.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub struct Found {
    pub path: PathBuf,
    pub version: String,
    pub source: String,
}

impl Found {
    pub fn describe(&self) -> String {
        format!("{} ({}, dari {})", self.path.display(), self.version, self.source)
    }
}

// Cache: (kunci manual, hasil). Hasil gagal ikut di-cache supaya preview
// tidak memindai Downloads berulang-ulang; tombol Cari Otomatis mengosongkan.
static CACHE: Mutex<Option<(String, Result<Found, String>)>> = Mutex::new(None);

pub fn clear_cache() {
    *CACHE.lock().unwrap() = None;
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Path manual boleh menunjuk file ffmpeg.exe ATAU folder yang berisi
/// ffmpeg.exe / bin\ffmpeg.exe. Tanda kutip dari copy-paste dibersihkan.
fn expand_manual(raw: &str) -> Vec<PathBuf> {
    let raw = raw.trim().trim_matches('"').trim();
    if raw.is_empty() {
        return Vec::new();
    }
    let p = PathBuf::from(raw);
    let mut v = vec![p.clone()];
    v.push(p.join("ffmpeg.exe"));
    v.push(p.join("bin").join("ffmpeg.exe"));
    v.push(p.join("ffmpeg"));
    v
}

fn push_candidate(list: &mut Vec<(PathBuf, &'static str)>, seen: &mut HashSet<String>,
                  path: PathBuf, source: &'static str) {
    let key = path.to_string_lossy().to_lowercase();
    if seen.insert(key) {
        list.push((path, source));
    }
}

fn dir_variants(list: &mut Vec<(PathBuf, &'static str)>, seen: &mut HashSet<String>,
                dir: &Path, source: &'static str) {
    for p in [
        dir.join("ffmpeg.exe"),
        dir.join("bin").join("ffmpeg.exe"),
        dir.join("ffmpeg").join("ffmpeg.exe"),
        dir.join("ffmpeg").join("bin").join("ffmpeg.exe"),
        dir.join("ffmpeg"),
    ] {
        push_candidate(list, seen, p, source);
    }
}

/// Pindai terbatas: cari ffmpeg.exe di bawah root sampai kedalaman tertentu.
/// Folder berat/tidak relevan dilewati; jumlah folder dibatasi.
fn scan_for_ffmpeg(root: &Path, max_depth: usize, budget: &mut usize, out: &mut Vec<PathBuf>) {
    if *budget == 0 || max_depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if path.is_file() {
            if name == "ffmpeg.exe" || name == "ffmpeg" {
                out.push(path);
            }
        } else if path.is_dir() {
            if matches!(name.as_str(),
                "node_modules" | ".git" | "appdata" | "windows" | "system32"
                | "$recycle.bin" | "system volume information") {
                continue;
            }
            scan_for_ffmpeg(&path, max_depth - 1, budget, out);
        }
    }
}

fn candidates(manual: &str) -> Vec<(PathBuf, &'static str)> {
    let mut list = Vec::new();
    let mut seen = HashSet::new();

    for p in expand_manual(manual) {
        push_candidate(&mut list, &mut seen, p, "path manual");
    }
    for var in ["FFMPEG_PATH", "FFMPEG"] {
        if let Some(p) = env_path(var) {
            for q in expand_manual(&p.to_string_lossy()) {
                push_candidate(&mut list, &mut seen, q, "environment");
            }
        }
    }

    let dir = exe_dir();
    dir_variants(&mut list, &mut seen, &dir, "sebelah exe");
    // Folder induk: exe kadang di subfolder, ffmpeg di folder atasnya.
    let mut parent = dir.parent().map(|p| p.to_path_buf());
    for _ in 0..3 {
        match parent {
            Some(p) => {
                dir_variants(&mut list, &mut seen, &p, "folder induk exe");
                parent = p.parent().map(|x| x.to_path_buf());
            }
            None => break,
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        dir_variants(&mut list, &mut seen, &cwd, "folder kerja");
    }

    // PATH (termasuk PATH lama yang belum ke-refresh GUI tetap dibaca apa adanya)
    if let Some(paths) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&paths) {
            push_candidate(&mut list, &mut seen, d.join("ffmpeg.exe"), "PATH");
            push_candidate(&mut list, &mut seen, d.join("ffmpeg"), "PATH");
        }
    }

    // Lokasi umum Windows
    let mut roots: Vec<PathBuf> = Vec::new();
    for fixed in [
        r"C:\ffmpeg", r"C:\ffmpeg\bin", r"C:\Program Files\ffmpeg",
        r"C:\Program Files (x86)\ffmpeg", r"D:\ffmpeg", r"D:\ffmpeg\bin",
        r"C:\ProgramData\chocolatey\bin",
    ] {
        roots.push(PathBuf::from(fixed));
    }
    if let Some(home) = env_path("USERPROFILE").or_else(|| env_path("HOME")) {
        for sub in [
            "scoop\\shims", "scoop\\apps\\ffmpeg\\current\\bin",
            "Downloads", "Desktop", "Documents",
        ] {
            roots.push(home.join(sub.replace('\\', std::path::MAIN_SEPARATOR_STR)));
        }
    }
    if let Some(local) = env_path("LOCALAPPDATA") {
        roots.push(local.join("Microsoft").join("WinGet").join("Links"));
        roots.push(local.join("Microsoft").join("WinGet").join("Packages"));
        roots.push(local.join("Programs").join("ffmpeg"));
    }
    for root in &roots {
        dir_variants(&mut list, &mut seen, root, "lokasi umum");
    }

    // Pindai folder user: ffmpeg sering sudah ada tapi di folder proyek lain.
    let mut scanned: Vec<PathBuf> = Vec::new();
    let mut budget = 6000usize;
    if let Some(home) = env_path("USERPROFILE").or_else(|| env_path("HOME")) {
        for sub in ["Downloads", "Desktop", "Documents"] {
            scan_for_ffmpeg(&home.join(sub), 4, &mut budget, &mut scanned);
        }
    }
    if let Some(local) = env_path("LOCALAPPDATA") {
        scan_for_ffmpeg(
            &local.join("Microsoft").join("WinGet").join("Packages"),
            4, &mut budget, &mut scanned);
    }
    // Folder sebelah exe juga dipindai dangkal (subfolder proyek).
    scan_for_ffmpeg(&dir, 2, &mut budget, &mut scanned);
    // Yang paling dangkal dulu, lalu file terbesar (build utuh > stub).
    scanned.sort_by_key(|p| {
        let depth = p.components().count();
        let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        (depth, std::cmp::Reverse(size))
    });
    for p in scanned {
        push_candidate(&mut list, &mut seen, p, "hasil pindai folder user");
    }
    list
}

/// Jalankan `ffmpeg -version` dengan batas waktu; kembalikan baris pertama.
fn probe(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("tidak bisa dibaca: {e}"))?;
    if !meta.is_file() {
        return Err("bukan file".into());
    }
    if meta.len() < 100_000 {
        return Err(format!("file terlalu kecil ({} byte), kemungkinan bukan ffmpeg utuh", meta.len()));
    }
    let mut cmd = Command::new(path);
    cmd.args(["-hide_banner", "-version"])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| format!("gagal dijalankan: {e}"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if std::time::Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("ffmpeg -version tidak selesai dalam 6 detik".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Err(e) => return Err(format!("gagal menunggu ffmpeg: {e}")),
        }
    }
    let out = child.wait_with_output().map_err(|e| format!("gagal baca output: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string()
        + &String::from_utf8_lossy(&out.stderr);
    let first = text.lines().next().unwrap_or("").trim().to_string();
    if first.to_lowercase().starts_with("ffmpeg version") {
        Ok(first)
    } else if out.status.success() && !first.is_empty() {
        Ok(first)
    } else {
        Err(format!("bukan ffmpeg yang jalan (exit {}, output: {})",
            out.status, first.chars().take(120).collect::<String>()))
    }
}

fn resolve_uncached(manual: &str) -> Result<Found, String> {
    let cands = candidates(manual);
    let mut rejected: Vec<String> = Vec::new();
    let mut existing = 0usize;
    for (path, source) in &cands {
        if !path.is_file() {
            continue;
        }
        existing += 1;
        match probe(path) {
            Ok(version) => {
                return Ok(Found { path: path.clone(), version, source: source.to_string() });
            }
            Err(e) => rejected.push(format!("{} -> {e}", path.display())),
        }
    }
    let mut msg = format!(
        "ffmpeg tidak ketemu. Sudah dicari di {} lokasi (sebelah exe, folder induk, PATH, \
         C:\\ffmpeg, scoop/chocolatey/winget, dan pindai Downloads/Desktop/Documents).",
        cands.len());
    if existing > 0 {
        msg += &format!(" Ada {existing} file bernama ffmpeg tapi tidak bisa jalan: {}",
            rejected.iter().take(3).cloned().collect::<Vec<_>>().join(" | "));
    }
    msg += " Isi path manual di panel FFMPEG (file ffmpeg.exe atau foldernya), \
            atau klik Unduh ffmpeg Otomatis.";
    Err(msg)
}

/// Resolve dengan cache. `manual` dari config `ffmpeg_path` (boleh kosong).
pub fn resolve(manual: &str) -> Result<Found, String> {
    let key = manual.trim().to_string();
    {
        let cache = CACHE.lock().unwrap();
        if let Some((k, result)) = &*cache {
            if *k == key {
                return result.clone();
            }
        }
    }
    let result = resolve_uncached(&key);
    *CACHE.lock().unwrap() = Some((key, result.clone()));
    result
}

/// Unduh ffmpeg essentials resmi (gyan.dev) ke sebelah exe. Dipakai hanya
/// saat user klik tombolnya; setelah itu pencarian menemukan file lokal.
pub fn download_beside_exe(log: &dyn Fn(String)) -> Result<Found, String> {
    let dir = exe_dir();
    let zip = dir.join("ffmpeg-download.zip");
    let extract = dir.join("ffmpeg-download");
    log("Mengunduh ffmpeg dari gyan.dev (sekitar 30 MB)...".into());
    let mut cmd = Command::new("curl.exe");
    cmd.args(["-L", "--fail", "--retry", "2", "-o"])
        .arg(&zip)
        .arg("https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip")
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let status = cmd.status().map_err(|e| format!("curl.exe gagal jalan: {e}"))?;
    if !status.success() {
        return Err(format!("unduhan ffmpeg gagal (curl exit {status}). Cek internet lalu coba lagi."));
    }
    let size = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
    if size < 5_000_000 {
        return Err(format!("unduhan ffmpeg tidak utuh ({size} byte). Coba lagi."));
    }
    log("Mengekstrak ffmpeg...".into());
    let _ = std::fs::remove_dir_all(&extract);
    let mut ps = Command::new("powershell");
    ps.args(["-NoProfile", "-Command"])
        .arg(format!(
            "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
            zip.display(), extract.display()))
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        ps.creation_flags(0x0800_0000);
    }
    let status = ps.status().map_err(|e| format!("PowerShell gagal jalan: {e}"))?;
    if !status.success() {
        return Err(format!("ekstrak ffmpeg gagal (PowerShell exit {status})."));
    }
    let mut found = Vec::new();
    let mut budget = 2000usize;
    scan_for_ffmpeg(&extract, 4, &mut budget, &mut found);
    let src = found.into_iter().next()
        .ok_or("ffmpeg.exe tidak ada di dalam arsip unduhan.")?;
    let dest = dir.join("ffmpeg.exe");
    std::fs::copy(&src, &dest)
        .map_err(|e| format!("gagal menyalin ffmpeg.exe ke sebelah exe: {e}"))?;
    let _ = std::fs::remove_file(&zip);
    let _ = std::fs::remove_dir_all(&extract);
    clear_cache();
    let found = resolve("")?;
    log(format!("ffmpeg terpasang: {}", found.describe()));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_file_dan_folder() {
        let v = expand_manual(r#""C:\tools\ffmpeg""#);
        assert!(v.iter().any(|p| p.ends_with("ffmpeg.exe")));
        assert!(v.iter().any(|p| p.to_string_lossy().contains("bin")));
        assert!(expand_manual("  ").is_empty());
    }

    #[test]
    fn pindai_menemukan_di_subfolder() {
        let base = std::env::temp_dir().join(format!("tsl-ffmpeg-test-{}", std::process::id()));
        let nested = base.join("Compressed").join("segment-zero-demo");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("ffmpeg.exe"), vec![0u8; 200_000]).unwrap();
        let mut out = Vec::new();
        let mut budget = 1000usize;
        scan_for_ffmpeg(&base, 4, &mut budget, &mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].ends_with("ffmpeg.exe"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn probe_menolak_file_kecil() {
        let p = std::env::temp_dir().join(format!("tsl-ffmpeg-kecil-{}.exe", std::process::id()));
        std::fs::write(&p, b"bukan ffmpeg").unwrap();
        assert!(probe(&p).is_err());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn kandidat_tidak_dobel_dan_manual_duluan() {
        let list = candidates(r"C:\punyaku\ffmpeg.exe");
        assert_eq!(list[0].0, PathBuf::from(r"C:\punyaku\ffmpeg.exe"));
        let mut seen = HashSet::new();
        for (p, _) in &list {
            assert!(seen.insert(p.to_string_lossy().to_lowercase()));
        }
        assert!(list.len() > 10);
    }
}
