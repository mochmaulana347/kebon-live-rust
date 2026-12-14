#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! TikTok Studio Lite (versi Rust) — alat live ringan, BUKAN aplikasi resmi TikTok.
//! GUI mirip TikTok LIVE Studio: preview scene, panel source, chat, kontrol live.
//! Default (double-click) = GUI: Login QR, Cek Akun, Buat Room, Go Live, log.
//! CLI tetap: qr | whoami | create | live | streamkey
//!
//! Parameter passport/webcast mengikuti bridge tiktok-studio-lite:
//! aid=8311, app_name=tiktok_live_studio, channel=studio,
//! device_platform=windows, version 1.41.2, device_id/install_id persisten.
//! Tanpa parameter itu passport balas error_code 3 "Enter the correct parameter".

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use eframe::egui;

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn load_config() -> HashMap<String, String> {
    let mut cfg = HashMap::new();
    if let Ok(text) = std::fs::read_to_string(exe_dir().join("kebon-live.txt")) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') { continue; }
            if let Some((k, v)) = line.split_once('=') {
                cfg.insert(k.trim().to_lowercase(), v.trim().to_string());
            }
        }
    }
    cfg
}
fn get(cfg: &HashMap<String, String>, key: &str, default: &str) -> String {
    cfg.get(key).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| default.to_string())
}
fn find_ffmpeg() -> String {
    let local = exe_dir().join("ffmpeg.exe");
    if local.exists() { local.to_string_lossy().into_owned() } else { "ffmpeg".to_string() }
}

// ---------- parameter umum bridge ----------
fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn rand_digits() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos()).unwrap_or(0);
    let mut x = (t as u64) ^ ((std::process::id() as u64) << 32) ^ 0x9e3779b97f4a7c15;
    let mut s = String::from("73");
    for _ in 0..17 {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        s.push(char::from_digit((x % 10) as u32, 10).unwrap());
    }
    s
}

fn device_ids() -> (String, String) {
    let path = exe_dir().join("kebon-device.txt");
    if let Ok(text) = std::fs::read_to_string(&path) {
        let mut d = String::new(); let mut i = String::new();
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("device=") { d = v.trim().to_string(); }
            if let Some(v) = line.strip_prefix("install=") { i = v.trim().to_string(); }
        }
        if !d.is_empty() && !i.is_empty() { return (d, i); }
    }
    let (d, i) = (rand_digits(), rand_digits());
    let _ = std::fs::write(&path, format!("device={d}\ninstall={i}\n"));
    (d, i)
}

fn common_query() -> String {
    let (did, iid) = device_ids();
    let params: [(&str, &str); 19] = [
        ("aid", "8311"), ("app_name", "tiktok_live_studio"), ("channel", "studio"),
        ("device_platform", "windows"), ("version_code", "1.41.2"), ("version_name", "1.41.2"),
        ("webcast_sdk_version", "1412"), ("live_mode", "6"), ("language", "en"),
        ("app_language", "en"), ("webcast_language", "en"),
        ("device_id", &did), ("install_id", &iid),
        ("timezone_name", "Asia/Bangkok"), ("screen_width", "1920"), ("screen_height", "1080"),
        ("browser_language", "en-US"), ("browser_platform", "Win32"), ("browser_name", "Mozilla"),
    ];
    params.iter().map(|(k, v)| format!("{k}={}", url_encode(v))).collect::<Vec<_>>().join("&")
}

fn with_common(url: &str) -> String {
    let sep = if url.contains('?') { "&" } else { "?" };
    format!("{url}{sep}{}", common_query())
}

static SESSION_FILE: Mutex<Option<String>> = Mutex::new(None);
fn set_session_file(name: &str) { *SESSION_FILE.lock().unwrap() = Some(name.to_string()); }
fn jar_path() -> PathBuf {
    let name = SESSION_FILE.lock().unwrap().clone().unwrap_or_else(|| "kebon-session.txt".into());
    if name.contains('/') || name.contains('\\') { exe_dir().join(name) } else { exe_dir().join(name) }
}
fn accounts_dir() -> PathBuf { let d = exe_dir().join("accounts"); let _ = std::fs::create_dir_all(&d); d }
fn list_accounts() -> Vec<String> {
    let mut v = Vec::new();
    // migrasi sesi lama jadi akun pertama
    let old = exe_dir().join("kebon-session.txt");
    if old.exists() && !accounts_dir().join("akun-utama.txt").exists() {
        let _ = std::fs::copy(&old, accounts_dir().join("akun-utama.txt"));
    }
    if let Ok(rd) = std::fs::read_dir(accounts_dir()) {
        for e in rd.flatten() {
            if let Some(n) = e.file_name().to_str().and_then(|n| n.strip_suffix(".txt")) { v.push(n.to_string()); }
        }
    }
    v.sort(); v
}
fn save_config(cfg: &HashMap<String,String>) {
    let mut keys: Vec<_> = cfg.keys().collect(); keys.sort();
    let mut text = String::from("# TikTok Studio Lite (Rust) config\n");
    for k in keys { text.push_str(&format!("{k}={}\n", cfg[k])); }
    let _ = std::fs::write(exe_dir().join("kebon-live.txt"), text);
}

// Cookie sesi dikelola sendiri (bukan jar curl): cookie dari domain assurance
// mana pun (tiktokv.com/.us/.eu) disinkron ke semua host TikTok, persis
// syncSessionCookiesAcrossDomains di bridge. Jar curl lama menyimpan cookie
// per-domain, jadi sessionid dari api16-*.tiktokv.com tidak pernah terkirim
// ke www.tiktok.com -> account/info "session expired" padahal baru scan.
const AUTH_COOKIES: [&str; 17] = [
    "sessionid", "sessionid_ss", "sid_tt", "sid_guard", "uid_tt", "uid_tt_ss",
    "odin_tt", "sid_ucp_v1", "ssid_ucp_v1", "store-idc", "tt-target-idc",
    "store-country-code", "cmpl_token", "passport_csrf_token",
    "passport_csrf_token_default", "ttwid", "msToken",
];

fn load_cookies() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let Ok(text) = std::fs::read_to_string(jar_path()) else { return out };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() { continue; }
        if line.starts_with('#') && !line.starts_with("#HttpOnly_") { continue; }
        // Format lama Netscape jar curl: domain \t flag \t path \t secure \t expiry \t name \t value
        let fields: Vec<&str> = line.split('\t').collect();
        let (name, value) = if fields.len() >= 7 {
            (fields[5].trim().to_string(), fields[6].trim().to_string())
        } else if let Some((k, v)) = line.split_once('=') {
            (k.trim().to_string(), v.trim().to_string())
        } else { continue };
        if name.is_empty() || value.is_empty() || value == "deleted" { continue; }
        if let Some(e) = out.iter_mut().find(|(n, _)| *n == name) { e.1 = value; }
        else { out.push((name, value)); }
    }
    out
}

fn save_cookies(cookies: &[(String, String)]) {
    // Jangan pernah menimpa sesi bagus dengan kosong.
    if cookies.is_empty() { return; }
    let mut text = String::from("# TikTok Studio Lite (Rust) session - JANGAN DIBAGIKAN\n");
    for (n, v) in cookies { text.push_str(&format!("{n}={v}\n")); }
    let _ = std::fs::write(jar_path(), text);
}

fn merge_cookies(new_pairs: Vec<(String, String)>, drop_idc: bool) -> Vec<(String, String)> {
    let mut cookies = load_cookies();
    for (name, value) in new_pairs {
        if value.is_empty() || value == "deleted" { continue; }
        // Aturan bridge: store-idc/tt-target-idc pra-login dari get_qrcode dibuang
        // supaya polling QR tidak salah rute region.
        if drop_idc && (name == "store-idc" || name == "tt-target-idc") { continue; }
        if let Some(e) = cookies.iter_mut().find(|(n, _)| *n == name) {
            if e.1 != value { e.1 = value; }
        } else { cookies.push((name, value)); }
    }
    // Sintesis sessionid dari sessionid_ss, uid_tt dari uid_tt_ss (bridge CD).
    for (dst, src) in [("sessionid", "sessionid_ss"), ("uid_tt", "uid_tt_ss")] {
        if !cookies.iter().any(|(n, _)| n == dst) {
            if let Some((_, v)) = cookies.iter().find(|(n, _)| n == src).cloned() {
                cookies.push((dst.to_string(), v));
            }
        }
    }
    save_cookies(&cookies);
    cookies
}

fn cookie_header() -> String {
    load_cookies().iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
}

fn session_cookie_names() -> Vec<String> {
    load_cookies().into_iter().map(|(n, _)| n)
        .filter(|n| AUTH_COOKIES.contains(&n.as_str())).collect()
}

fn parse_set_cookies(headers: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in headers.lines() {
        let line = line.trim();
        let Some(rest) = line.to_lowercase().strip_prefix("set-cookie:").map(|_| &line[11..]) else { continue };
        let first = rest.split(';').next().unwrap_or("").trim();
        if let Some((k, v)) = first.split_once('=') {
            let (k, v) = (k.trim().to_string(), v.trim().to_string());
            if !k.is_empty() && !v.is_empty() && v != "deleted" { out.push((k, v)); }
        }
    }
    out
}

fn curl_req(url: &str, form: Option<&str>) -> String {
    curl_req_opts(url, form, false)
}

fn curl_req_opts(url: &str, form: Option<&str>, drop_idc: bool) -> String {
    let full = with_common(url);
    let mut cmd = Command::new("curl");
    cmd.args(["-s", "-L", "--max-time", "30", "-D", "-",
        "-A", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        "-H", "Referer: https://www.tiktok.com/ucenter_web/live_studio/login",
        "-H", "sdk_aid: 8311"]);
    let cookie = cookie_header();
    if !cookie.is_empty() {
        cmd.args(["-H", &format!("Cookie: {cookie}")]);
    }
    if let Some(f) = form {
        cmd.args(["-X", "POST", "-H", "Content-Type: application/x-www-form-urlencoded; charset=UTF-8", "--data", f]);
    }
    cmd.arg(&full);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    match cmd.output() {
        Ok(o) => {
            let raw = String::from_utf8_lossy(&o.stdout).into_owned();
            // Pisahkan blok header (bisa >1 karena redirect) dari body JSON.
            let mut rest = raw.as_str();
            let mut headers_all = String::new();
            loop {
                let t = rest.trim_start_matches(['\r', '\n']);
                if !t.to_lowercase().starts_with("http/") { rest = t; break; }
                match t.find("\r\n\r\n").or_else(|| t.find("\n\n")) {
                    Some(i) => {
                        headers_all.push_str(&t[..i]);
                        headers_all.push('\n');
                        rest = &t[i..];
                    }
                    None => { rest = t; break; }
                }
            }
            let pairs = parse_set_cookies(&headers_all);
            if !pairs.is_empty() { merge_cookies(pairs, drop_idc); }
            rest.trim_start().to_string()
        }
        Err(e) => format!("{{\"error\":\"curl gagal: {e}\"}}"),
    }
}

fn json_str(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let mut from = 0;
    while let Some(i) = json[from..].find(&pat) {
        let rest = json[from + i + pat.len()..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('"') {
                let mut out = String::new();
                let mut chars = rest.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => { if let Some(n) = chars.next() {
                            if n == 'u' {
                                let hex: String = chars.by_ref().take(4).collect();
                                if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) { out.push(c); }
                            } else { out.push(match n { '/' => '/', 'n' => '\n', 't' => '\t', o => o }); }
                        } }
                        '"' => return Some(out),
                        _ => out.push(c),
                    }
                }
                return Some(out);
            }
            let num: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
            if !num.is_empty() { return Some(num); }
        }
        from += i + pat.len();
    }
    None
}

// ---------- QR login ----------
struct QrInfo { token: String, index_url: String, client_secret: String }

fn gen_client_secret() -> String {
    let alphabet = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos()).unwrap_or(0);
    let mut x = (t as u64) ^ ((std::process::id() as u64) << 32) ^ 0x2545f4914f6cdd1d;
    (0..8).map(|_| {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        alphabet[(x % 36) as usize] as char
    }).collect()
}

fn inject_client_secret(index_url: &str, secret: &str) -> String {
    // Persis bridge: client_secret disuntik ke next_url di dalam qrcode_index_url.
    let Some(i) = index_url.find("next_url=") else { return index_url.to_string() };
    let (head, tail) = index_url.split_at(i + "next_url=".len());
    let (next_enc, rest) = match tail.find('&') {
        Some(j) => (&tail[..j], &tail[j..]),
        None => (tail, ""),
    };
    let decoded = percent_decode(next_enc);
    let sep = if decoded.contains('?') { "&" } else { "?" };
    let new_next = format!("{decoded}{sep}client_secret={secret}");
    format!("{head}{}{rest}", url_encode(&new_next))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v); i += 3; continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn fetch_qr(log: &dyn Fn(String)) -> Option<QrInfo> {
    let next = url_encode("https://www.tiktok.com");
    let secret = gen_client_secret();
    let endpoints = [
        format!("https://api16-normal-c-alisg.tiktokv.com/passport/web/get_qrcode/?next={next}&service={next}"),
        format!("https://api.tiktokv.com/passport/web/get_qrcode/?next={next}&service={next}"),
        format!("https://www.tiktok.com/passport/web/get_qrcode/?next={next}"),
    ];
    for ep in &endpoints {
        // drop_idc=true: buang store-idc pra-login (aturan bridge).
        let resp = curl_req_opts(ep, None, true);
        if let (Some(token), Some(index_url)) = (json_str(&resp, "token"), json_str(&resp, "qrcode_index_url")) {
            log(format!("QR didapat dari {}", ep.split('/').nth(2).unwrap_or("")));
            return Some(QrInfo { token, index_url: inject_client_secret(&index_url, &secret), client_secret: secret });
        }
        log(format!("Endpoint gagal: {}", summary(&resp)));
    }
    None
}

fn summary(resp: &str) -> String {
    let code = json_str(resp, "status_code")
        .or_else(|| json_str(resp, "error_code")).unwrap_or_else(|| "?".into());
    let msg = json_str(resp, "prompts")
        .or_else(|| json_str(resp, "message"))
        .or_else(|| json_str(resp, "description")).unwrap_or_default();
    format!("status_code={code} message={msg}")
}

fn poll_qr(qr: &QrInfo, log: &dyn Fn(String)) -> bool {
    let next = url_encode("https://www.tiktok.com");
    // Semua domain assurance bridge, web + mobile.
    let domains = ["api16-normal-c-alisg.tiktokv.com", "api16-normal-useast5.tiktokv.us",
                   "api16-normal-no1a.tiktokv.eu", "api.tiktokv.com", "www.tiktok.com"];
    for i in 0..60 {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let mut best = String::new();
        let mut redirect = String::new();
        for d in domains {
            for path in [
                format!("https://{d}/passport/web/check_qrconnect/?token={}&next={next}&service={next}&multi_login=1", url_encode(&qr.token)),
                format!("https://{d}/passport/mobile/check_qrconnect/?token={}&service={next}&multi_login=1", url_encode(&qr.token)),
            ] {
                let resp = curl_req(&path, None);
                let st = json_str(&resp, "status").unwrap_or_default();
                let rank = |s: &str| match s { "confirmed" => 5, "scanned" => 4, "expired" | "refuse" | "error" => 3, "new" => 2, _ => 0 };
                // Winner utamakan client_secret cocok (bridge exactSecretMatch).
                let secret_ok = json_str(&resp, "client_secret").as_deref() == Some(qr.client_secret.as_str());
                if rank(&st) > rank(&best) || (secret_ok && rank(&st) >= 4) {
                    if rank(&st) >= rank(&best) { best = st.clone(); }
                    if let Some(r) = json_str(&resp, "redirect_url") {
                        if r.starts_with("http") { redirect = r; }
                    }
                }
                if st == "confirmed" || st == "scanned" { break; }
            }
            if best == "confirmed" { break; }
        }
        log(format!("[{i}] status QR: {}", if best.is_empty() { "?" } else { &best }));
        match best.as_str() {
            "confirmed" => {
                // Ikuti redirect_url untuk cookie sesi web tambahan (bridge).
                if !redirect.is_empty() { let _ = curl_req(&redirect, None); }
                // Sinkron ulang + sintesis sessionid/uid_tt.
                merge_cookies(Vec::new(), false);
                let names = session_cookie_names();
                log(format!("Login terkonfirmasi. Cookie sesi: {}", names.join(", ")));
                if !names.iter().any(|n| n == "sessionid" || n == "sessionid_ss" || n == "sid_tt") {
                    log("PERINGATAN: cookie sessionid belum ada, coba Login QR lagi.".into());
                }
                return true;
            }
            "expired" | "refuse" | "error" => { log(format!("QR {best}. Klik Login QR lagi.")); return false; }
            _ => {}
        }
    }
    log("Timeout menunggu scan.".into());
    false
}

fn whoami(log: &dyn Fn(String)) {
    merge_cookies(Vec::new(), false);
    for host in ["www.tiktok.com", "api16-normal-c-alisg.tiktokv.com", "api.tiktokv.com"] {
        let resp = curl_req(&format!("https://{host}/passport/web/account/info/"), None);
        let name = json_str(&resp, "screen_name")
            .or_else(|| json_str(&resp, "nickname"))
            .or_else(|| json_str(&resp, "username"));
        if let Some(n) = name {
            log(format!("Akun login: {n} (via {host})"));
            return;
        }
        log(format!("account/info {host}: {}", summary(&resp)));
    }
    log(format!("Cookie sesi ada: {}", session_cookie_names().join(", ")));
}

// ---------- room / live ----------
// Cari semua string rtmp:// atau rtmpq:// di JSON bersarang mana pun
// (data.stream_url.push_urls[], rtmp_push_url, dll).
fn find_push_candidates(json: &str) -> Vec<String> {
    let clean = json.replace("\\/", "/").replace("\\u0026", "&").replace("\\u003d", "=");
    let mut out: Vec<String> = Vec::new();
    for scheme in ["rtmp://", "rtmpq://", "rtmps://"] {
        let mut from = 0;
        while let Some(i) = clean[from..].find(scheme) {
            let start = from + i;
            let url: String = clean[start..].chars()
                .take_while(|c| !matches!(c, '"' | ' ' | '\\' | '<' | '>'))
                .collect();
            if url.len() > scheme.len() + 4 && !out.contains(&url) { out.push(url); }
            from = start + scheme.len();
        }
    }
    out
}

fn create_room(title: &str, log: &dyn Fn(String)) -> Option<(String, String, Vec<String>)> {
    merge_cookies(Vec::new(), false);
    for host in ["https://webcast.tiktokv.com", "https://webcast16-normal-c-alisg.tiktokv.com"] {
        let ci = curl_req(&format!("{host}/webcast/room/create_info/"), None);
        log(format!("create_info {host}: {}", summary(&ci)));
        // cover.uri bersarang: cari "cover" dulu baru "uri" setelahnya.
        let cover = ci.find("\"cover\"")
            .and_then(|i| json_str(&ci[i..], "uri"))
            .unwrap_or_default();
        let form = format!(
            "title={}&live_studio=1&gen_replay=true&chat_auth=1&gift_auth=1&age_restricted=0&cover_uri={}&close_room_when_close_stream=false&hashtag_id=&game_tag_id=&screenshot_cover_status=1&multi_stream_scene=0&chat_l2=2&star_comment_switch=true&multi_stream_source=1&open_commercial_content_toggle=false&commercial_content_promote_myself=false&commercial_content_promote_third_party=false&rtc_net_enabled=false&visible_scope_type=0",
            url_encode(title), url_encode(&cover));
        let resp = curl_req(&format!("{host}/webcast/room/create/"), Some(&form));
        let code = json_str(&resp, "status_code").unwrap_or_else(|| "?".into());
        let room = json_str(&resp, "id_str")
            .or_else(|| json_str(&resp, "room_id"))
            .unwrap_or_default();
        let stream = json_str(&resp, "stream_id_str")
            .or_else(|| json_str(&resp, "stream_id"))
            .unwrap_or_else(|| room.clone());
        let candidates = find_push_candidates(&resp);
        // Urut kandidat: rtmp:// bertoken dulu, rtmp polos, rtmps, rtmpq terakhir.
        let mut cands = candidates.clone();
        cands.sort_by_key(|u| {
            let base = if u.starts_with("rtmp://") { 0 } else if u.starts_with("rtmps://") { 2 } else { 3 };
            base + if u.contains('?') { 0 } else { 1 }
        });
        let push = cands.first().cloned().unwrap_or_default();
        log(format!("create {host}: status_code={code} room={} stream_url={} push_candidates={}",
            if room.is_empty() { "-" } else { &room },
            if resp.contains("\"stream_url\"") { "ada" } else { "tidak ada" },
            candidates.len()));
        if code != "0" {
            log(format!("create ditolak: {}", summary(&resp)));
        }
        if !push.is_empty() {
            if push.starts_with("rtmpq://") {
                log("PERINGATAN: push_url hanya rtmpq (QUIC), ffmpeg mungkin gagal.".into());
            }
            return Some((room, stream, cands));
        }
    }
    None
}

fn ping_anchor(room: &str, stream: &str, status: &str, log: &dyn Fn(String)) {
    let form = format!("room_id={room}&status={status}&stream_id={stream}");
    let resp = curl_req("https://webcast.tiktokv.com/webcast/room/ping/anchor/", Some(&form));
    log(format!("ping {status}: {}", &resp[..resp.len().min(160)]));
}

// ---------- Scene & source layer (konsep OBS Lite) ----------
#[derive(Clone)]
struct Source {
    kind: String, name: String, visible: bool,
    x: i32, y: i32, w: i32, h: i32, // persen canvas
    text: String, path: String, window: String, url: String, device: String,
}
impl Source {
    fn new(kind: &str) -> Self {
        let name = match kind {
            "desktop" => "Display Capture", "monitor" => "Display Pilihan",
            "window" => "Window Capture", "url" => "Browser Source",
            "image" => "Gambar", "text" => "Teks", "camera" => "Kamera",
            _ => "Source",
        }.to_string();
        Self { kind: kind.into(), name, visible: true, x: 0, y: 0, w: 100, h: 100,
            text: "Teks live".into(), path: String::new(), window: String::new(),
            url: "http://127.0.0.1:8770".into(), device: String::new() }
    }
}
#[derive(Clone)]
struct Scene { name: String, sources: Vec<Source> }

static CURRENT_SCENE: Mutex<Option<Scene>> = Mutex::new(None);
fn set_current_scene(s: Scene) { *CURRENT_SCENE.lock().unwrap() = Some(s); }
fn current_scene(cfg: &HashMap<String,String>) -> Scene {
    if let Some(s) = CURRENT_SCENE.lock().unwrap().clone() { return s; }
    // fallback kompatibilitas config lama
    let mut src = Source::new(&get(cfg, "capture", "desktop"));
    src.window = get(cfg, "window", "");
    src.url = get(cfg, "url", "");
    Scene { name: "Scene 1".into(), sources: vec![src] }
}
fn clean_field(s: &str) -> String { s.replace(['|', '\n', '\r'], " ") }
fn save_scenes(scenes: &[Scene], active: usize) {
    let mut t = format!("ACTIVE|{active}\n");
    for sc in scenes {
        t.push_str(&format!("SCENE|{}\n", clean_field(&sc.name)));
        for s in &sc.sources {
            t.push_str(&format!("SRC|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
                s.kind, clean_field(&s.name), if s.visible {1} else {0},
                s.x, s.y, s.w, s.h, clean_field(&s.text), clean_field(&s.path),
                clean_field(&s.window), clean_field(&s.url), clean_field(&s.device)));
        }
    }
    let _ = std::fs::write(exe_dir().join("scenes.txt"), t);
}
fn load_scenes() -> (Vec<Scene>, usize) {
    let mut scenes: Vec<Scene> = Vec::new();
    let mut active = 0usize;
    if let Ok(text) = std::fs::read_to_string(exe_dir().join("scenes.txt")) {
        for line in text.lines() {
            let f: Vec<&str> = line.split('|').collect();
            match f.first().copied() {
                Some("ACTIVE") => active = f.get(1).and_then(|v| v.parse().ok()).unwrap_or(0),
                Some("SCENE") => scenes.push(Scene { name: f.get(1).unwrap_or(&"Scene").to_string(), sources: Vec::new() }),
                Some("SRC") if f.len() >= 13 => {
                    if let Some(sc) = scenes.last_mut() {
                        let num = |i: usize, d: i32| f.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
                        sc.sources.push(Source {
                            kind: f[1].into(), name: f[2].into(), visible: f[3] == "1",
                            x: num(4,0), y: num(5,0), w: num(6,100), h: num(7,100),
                            text: f[8].into(), path: f[9].into(), window: f[10].into(),
                            url: f[11].into(), device: f[12].into(),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    if scenes.is_empty() {
        scenes.push(Scene { name: "Scene Utama".into(), sources: vec![Source::new("desktop")] });
        scenes.push(Scene { name: "Scene Browser".into(), sources: vec![Source::new("url")] });
    }
    if active >= scenes.len() { active = 0; }
    (scenes, active)
}
fn escape_drawtext(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'").replace(':', "\\:").replace('%', "\\%")
}

// Bangun argumen ffmpeg dari scene: semua source visual jadi input,
// dikomposit filter_complex overlay sesuai urutan layer (bawah -> atas),
// teks via drawtext, audio mixer mic+desktop via volume+amix.
fn build_args_scene(cfg: &HashMap<String,String>, scene: &Scene, rtmp: &str, preview: bool) -> Vec<String> {
    let fps = get(cfg, "fps", "30");
    let (ow, oh): (i32, i32) = if preview { (360, 640) } else {
        (get(cfg,"width","720").parse().unwrap_or(720), get(cfg,"height","1280").parse().unwrap_or(1280))
    };
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(),
        if preview {"error".into()} else {"info".into()}];
    // input 0: canvas hitam
    a.extend(["-f".into(), "lavfi".into(), "-i".into(),
        format!("color=c=black:s={ow}x{oh}:r={fps}")]);
    let mut filters: Vec<String> = vec![format!("[0:v]setsar=1,format=yuv420p[base0]")];
    let mut base = "base0".to_string();
    let mut input_idx = 1usize;
    for (si, s) in scene.sources.iter().enumerate() {
        if !s.visible { continue; }
        let sw = (ow * s.w.clamp(5,100) / 100).max(16);
        let sh = (oh * s.h.clamp(5,100) / 100).max(16);
        let sx = ow * s.x.clamp(0,95) / 100;
        let sy = oh * s.y.clamp(0,95) / 100;
        if s.kind == "text" {
            let fs = (oh / 28).max(14);
            filters.push(format!(
                "[{base}]drawtext=fontfile='C\\:/Windows/Fonts/arial.ttf':text='{}':fontsize={fs}:fontcolor=white:borderw=2:bordercolor=black:x={sx}:y={sy}[base{}]",
                escape_drawtext(&s.text), si + 1));
            base = format!("base{}", si + 1);
            continue;
        }
        match s.kind.as_str() {
            "image" => {
                if s.path.is_empty() { continue; }
                a.extend(["-loop".into(), "1".into(), "-framerate".into(), fps.clone(),
                          "-i".into(), s.path.clone()]);
            }
            "camera" => {
                if s.device.is_empty() { continue; }
                a.extend(["-f".into(), "dshow".into(), "-framerate".into(), fps.clone(),
                          "-i".into(), format!("video={}", s.device)]);
            }
            "monitor" => {
                a.extend(["-f".into(), "gdigrab".into(), "-framerate".into(), fps.clone(),
                          "-draw_mouse".into(), "0".into()]);
                let m = if s.path.contains(',') { s.path.clone() } else { get(cfg, "monitor", "0,0,1920,1080") };
                let p: Vec<&str> = m.split(',').collect();
                if p.len() == 4 {
                    a.extend(["-offset_x".into(), p[0].into(), "-offset_y".into(), p[1].into(),
                              "-video_size".into(), format!("{}x{}", p[2], p[3])]);
                }
                a.extend(["-i".into(), "desktop".into()]);
            }
            "window" | "url" => {
                a.extend(["-f".into(), "gdigrab".into(), "-framerate".into(), fps.clone(),
                          "-draw_mouse".into(), "0".into(), "-i".into(),
                          if s.window.is_empty() { "desktop".into() } else { format!("title={}", s.window) }]);
            }
            _ => {
                a.extend(["-f".into(), "gdigrab".into(), "-framerate".into(), fps.clone(),
                          "-draw_mouse".into(), "0".into(), "-i".into(), "desktop".into()]);
            }
        }
        filters.push(format!(
            "[{input_idx}:v]scale={sw}:{sh}:force_original_aspect_ratio=decrease,pad={sw}:{sh}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps}[ov{si}]"));
        filters.push(format!("[{base}][ov{si}]overlay={sx}:{sy}[base{}]", si + 1));
        base = format!("base{}", si + 1);
        input_idx += 1;
    }
    // audio mixer
    let mut audio_labels: Vec<String> = Vec::new();
    if !preview {
        for (key_on, key_dev, key_vol, label) in [
            ("mic_on","mic_device","mic_vol","amic"),
            ("desk_on","desk_device","desk_vol","adesk"),
        ] {
            let dev = get(cfg, key_dev, "");
            if get(cfg, key_on, "0") == "1" && !dev.is_empty() {
                a.extend(["-f".into(), "dshow".into(), "-i".into(), format!("audio={dev}")]);
                let vol: f32 = get(cfg, key_vol, "100").parse::<f32>().unwrap_or(100.0) / 100.0;
                filters.push(format!("[{input_idx}:a]volume={vol:.2},aresample=44100[{label}]"));
                audio_labels.push(label.to_string());
                input_idx += 1;
            }
        }
        if audio_labels.is_empty() {
            // kompatibilitas mode audio lama / silent
            let audio = get(cfg, "audio", "");
            if get(cfg, "audio_mode", "silent") != "silent" && !audio.is_empty() {
                a.extend(["-f".into(), "dshow".into(), "-i".into(), format!("audio={audio}")]);
                filters.push(format!("[{input_idx}:a]aresample=44100[amic]"));
                audio_labels.push("amic".into());
            } else {
                a.extend(["-f".into(), "lavfi".into(), "-i".into(),
                          "anullsrc=channel_layout=stereo:sample_rate=44100".into()]);
                filters.push(format!("[{input_idx}:a]anull[aout]"));
            }
        } else if audio_labels.len() == 1 {
            filters.push(format!("[{}]anull[aout]", audio_labels[0]));
        } else {
            let ins = audio_labels.iter().map(|l| format!("[{l}]")).collect::<String>();
            filters.push(format!("{ins}amix=inputs={}:duration=longest:dropout_transition=0[aout]", audio_labels.len()));
        }
    }
    if preview {
        filters.push(format!("[{base}]format=rgb24[vout]"));
        a.extend(["-filter_complex".into(), filters.join(";"),
                  "-map".into(), "[vout]".into(), "-frames:v".into(), "1".into(),
                  "-f".into(), "rawvideo".into(), "-".into()]);
        return a;
    }
    a.extend(["-filter_complex".into(), filters.join(";")]);
    let encoder = get(cfg, "encoder", "h264_qsv");
    let bitrate = get(cfg, "bitrate", "2500k");
    let gop = (fps.parse::<i32>().unwrap_or(30) * 2).to_string();
    a.extend(["-map".into(), format!("[{base}]"), "-map".into(), "[aout]".into(),
        "-c:v".into(), encoder.clone(), "-profile:v".into(), "main".into(), "-bf".into(), "0".into(),
        "-b:v".into(), bitrate.clone(), "-maxrate".into(), bitrate, "-bufsize".into(), "5000k".into(),
        "-g".into(), gop.clone(), "-keyint_min".into(), gop, "-sc_threshold".into(), "0".into(),
        "-r".into(), fps, "-preset".into(), "veryfast".into()]);
    if encoder != "libx264" { a.extend(["-async_depth".into(), "1".into()]); }
    a.extend(["-c:a".into(), "aac".into(), "-profile:a".into(), "aac_low".into(),
        "-b:a".into(), "96k".into(), "-ar".into(), "44100".into(), "-ac".into(), "2".into(),
        "-flvflags".into(), "no_duration_filesize".into(), "-f".into(), "flv".into(), rtmp.to_string()]);
    a
}

fn classify_ffmpeg(lines: &[String]) -> String {
    let j = lines.join("\n").to_lowercase();
    if j.contains("failed to find") && j.contains("window") || j.contains("could not find window") || j.contains("can't find window") {
        "jendela dengan judul itu tidak ketemu (buka Kebon Duren di browser, judul tab harus mengandung teks di kolom Jendela)".into()
    } else if j.contains("unknown encoder") || j.contains("encoder") && (j.contains("not found") || j.contains("error initializing") || j.contains("invalid argument")) && j.contains("qsv") {
        "encoder QuickSync (h264_qsv) gagal di laptop ini".into()
    } else if j.contains("operation not permitted") {
        "server TikTok menolak publish RTMP (URL/token kandidat ini ditolak), coba kandidat berikutnya".into()
    } else if j.contains("connection refused") || j.contains("connection reset") || j.contains("failed to connect") || j.contains("403") || j.contains("404") {
        "RTMP ditolak/putus dari server TikTok".into()
    } else if j.contains("no such file") || j.contains("not found") {
        "file/program tidak ketemu (cek ffmpeg.exe di sebelah exe ini)".into()
    } else if let Some(l) = lines.iter().rev().find(|l| {
        let x=l.to_lowercase(); x.contains("error") || x.contains("failed") || x.contains("invalid")
    }) {
        format!("ffmpeg: {}", &l[..l.len().min(180)])
    } else { "ffmpeg berhenti tanpa pesan error jelas".into() }
}

// Jalankan ffmpeg, stderr ditangkap ke log GUI (ringkas) + buffer alasan.
// Return (exit_ok, detik_berjalan, baris_stderr_terakhir)
fn run_ffmpeg_once(cfg: &HashMap<String,String>, scene: &Scene, push: &str, log: &dyn Fn(String),
                   live_pid: &Arc<Mutex<Option<u32>>>) -> (bool, u64, Vec<String>) {
    let args = build_args_scene(cfg, scene, push, false);
    let mut cmd = Command::new(find_ffmpeg());
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            log(format!("ffmpeg.exe tidak ketemu ({e}). Taruh ffmpeg.exe di sebelah exe ini, lalu Go Live lagi."));
            return (false, 0, vec![format!("spawn gagal: {e}")]);
        }
    };
    *live_pid.lock().unwrap() = Some(child.id());
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let reader = child.stderr.take().map(|err| {
        let lines = lines.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let low = line.to_lowercase();
                if low.contains("frame=") || low.contains("size=") && low.contains("time=") { continue; }
                let mut v = lines.lock().unwrap();
                v.push(line);
                if v.len() > 40 { v.remove(0); }
            }
        })
    });
    let t0 = std::time::Instant::now();
    let status = child.wait();
    let secs = t0.elapsed().as_secs();
    if let Some(r) = reader { let _ = r.join(); }
    *live_pid.lock().unwrap() = None;
    let lines = lines.lock().unwrap().clone();
    // Tampilkan baris penting saja ke log GUI
    for l in lines.iter().filter(|l| {
        let x=l.to_lowercase();
        x.contains("error")||x.contains("failed")||x.contains("invalid")||x.contains("could not")||x.contains("unknown")
    }).take(4) { log(format!("[ffmpeg] {}", &l[..l.len().min(200)])); }
    (status.map(|s| s.success()).unwrap_or(false), secs, lines)
}

// Push dengan fallback berurutan. Room TIDAK ditutup selama retry;
// hanya berhenti kalau user Stop atau semua cara gagal.
fn run_push(cfg: &HashMap<String,String>, pushes: &[String], log: &dyn Fn(String),
            stop: &Arc<AtomicBool>, live_pid: &Arc<Mutex<Option<u32>>>) {
    let scene = current_scene(cfg);
    let desktop_scene = Scene { name: "Fallback Desktop".into(), sources: vec![Source::new("desktop")] };
    let simple = scene.sources.len() <= 1 && scene.sources.first().map(|x| x.kind.as_str()) == Some("desktop");
    // (label, scene, encoder)
    let mut attempts: Vec<(String, Scene, String)> = vec![
        (format!("scene '{}' + QuickSync", scene.name), scene.clone(), "h264_qsv".into()),
        (format!("scene '{}' + libx264", scene.name), scene.clone(), "libx264".into()),
    ];
    if !simple {
        attempts.push(("fallback desktop + QuickSync".into(), desktop_scene.clone(), "h264_qsv".into()));
        attempts.push(("fallback desktop + libx264".into(), desktop_scene, "libx264".into()));
    }
    let mut all: Vec<(String, Scene, String, String)> = Vec::new();
    for (pi, push) in pushes.iter().enumerate() {
        for (label, sc, enc) in &attempts {
            all.push((format!("kandidat{} {label}", pi + 1), sc.clone(), enc.clone(), push.clone()));
        }
    }
    for (i, (label, sc, enc, push)) in all.iter().enumerate() {
        if stop.load(Ordering::SeqCst) { log("Live dihentikan user.".into()); return; }
        let mut c = cfg.clone();
        c.insert("encoder".into(), enc.clone());
        log(format!("Push cara {}: {label}...", i + 1));
        let (ok, secs, lines) = run_ffmpeg_once(&c, sc, push, log, live_pid);
        if stop.load(Ordering::SeqCst) { log("Live dihentikan user.".into()); return; }
        if secs >= 20 {
            log(format!("ffmpeg berhenti setelah {secs} detik. Penyebab: {}. Room ditutup; Go Live lagi untuk live ulang.", classify_ffmpeg(&lines)));
            return;
        }
        log(format!("Cara {} gagal cepat ({secs} detik): {}.{}", i + 1, classify_ffmpeg(&lines),
            if i + 1 < all.len() { " Coba cara berikutnya, room tetap terbuka..." } else { "" }));
        let _ = ok;
    }
    log("Semua cara push gagal. Room ditutup. Perbaiki penyebab di log di atas lalu Go Live lagi.".into());
}

// ---------- GUI: TikTok Studio Lite (versi Rust) ----------
// Layout meniru TikTok LIVE Studio: header kontrol live, panel source kiri,
// preview scene tengah, pengaturan + chat kanan, log bawah. Warna solid
// khas TikTok (#161823, pink #FE2C55, cyan #25F4EE), tanpa glow/gradient.
enum Msg { Log(String), Qr(egui::ColorImage), Busy(bool), Stats(String), Preview(egui::ColorImage) }

const BG: egui::Color32 = egui::Color32::from_rgb(22, 24, 35);
const PANEL: egui::Color32 = egui::Color32::from_rgb(30, 32, 45);
const PANEL2: egui::Color32 = egui::Color32::from_rgb(38, 41, 56);
const PINK: egui::Color32 = egui::Color32::from_rgb(254, 44, 85);
const CYAN: egui::Color32 = egui::Color32::from_rgb(37, 244, 238);
const MUTED: egui::Color32 = egui::Color32::from_rgb(170, 175, 190);

struct App {
    rx: Receiver<Msg>, tx: Sender<Msg>, log: Vec<String>, qr_tex: Option<egui::TextureHandle>,
    cfg: HashMap<String,String>, busy: bool, windows: Vec<String>, monitors: Vec<String>,
    audio_devices: Vec<String>, accounts: Vec<String>, new_account: String,
    live_pid: Arc<Mutex<Option<u32>>>, stop_flag: Arc<AtomicBool>,
    live_since: Option<std::time::Instant>, stats: String,
    preview_tex: Option<egui::TextureHandle>, preview_on: bool,
    scenes: Vec<Scene>, active_scene: usize, sel_source: usize, video_devices: Vec<String>,
    preview_busy: Arc<AtomicBool>, last_preview: std::time::Instant,
}
impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        let mut cfg = load_config();
        for (k,v) in [("title","Live seru hari ini"),("capture","desktop"),("width","720"),("height","1280"),
            ("fps","30"),("bitrate","2500k"),("encoder","h264_qsv"),("audio_mode","silent"),
            ("url","http://127.0.0.1:8770"),("account","akun-utama"),
            ("mic_on","0"),("mic_vol","100"),("desk_on","0"),("desk_vol","80")] {
            cfg.entry(k.into()).or_insert_with(|| v.into());
        }
        let accounts = list_accounts();
        let (scenes, active_scene) = load_scenes();
        let acc = cfg["account"].clone();
        set_session_file(&format!("accounts/{acc}.txt"));
        Self { rx, tx, log: vec!["TikTok Studio Lite (versi Rust) — bukan aplikasi resmi TikTok.".into(),
            "Login QR, pilih source, atur kualitas, klik GO LIVE.".into()], qr_tex: None, cfg, busy: false,
            windows: Vec::new(), monitors: Vec::new(), audio_devices: Vec::new(),
            accounts, new_account: String::new(), live_pid: Arc::new(Mutex::new(None)),
            stop_flag: Arc::new(AtomicBool::new(false)), live_since: None, stats: String::new(),
            preview_tex: None, preview_on: true, scenes, active_scene, sel_source: 0,
            video_devices: Vec::new(), preview_busy: Arc::new(AtomicBool::new(false)),
            last_preview: std::time::Instant::now() - std::time::Duration::from_secs(10) }
    }
    fn logger(tx: Sender<Msg>) -> impl Fn(String) { move |s| { let _ = tx.send(Msg::Log(s)); } }
    fn save_cfg(&self) { save_config(&self.cfg); }
    fn switch_account(&mut self, name: String) {
        self.cfg.insert("account".into(), name.clone());
        set_session_file(&format!("accounts/{name}.txt"));
        self.save_cfg(); self.accounts = list_accounts();
        self.log.push(format!("Akun aktif: {name}. Klik Cek Akun / Login QR."));
        self.do_whoami();
    }
    fn do_qr(&mut self) {
        self.busy = true; let tx = self.tx.clone();
        std::thread::spawn(move || {
            let log = Self::logger(tx.clone());
            if let Some(qr) = fetch_qr(&log) {
                match qrcode::QrCode::new(qr.index_url.as_bytes()) {
                    Ok(code) => {
                        let w = code.width(); let colors = code.to_colors();
                        let scale = 6usize; let quiet = 4usize; let size = (w + quiet*2)*scale;
                        let mut px = vec![255u8; size*size*4];
                        for y in 0..w { for x in 0..w { if colors[y*w+x]==qrcode::Color::Dark {
                            for dy in 0..scale { for dx in 0..scale {
                                let i = (((y+quiet)*scale+dy)*size + (x+quiet)*scale+dx)*4;
                                px[i]=0; px[i+1]=0; px[i+2]=0;
                            } }
                        } } }
                        let _ = tx.send(Msg::Qr(egui::ColorImage::from_rgba_unmultiplied([size,size],&px)));
                        log("Scan QR pakai aplikasi TikTok.".into());
                        if poll_qr(&qr,&log) { whoami(&log); }
                    }
                    Err(e) => log(format!("QR gagal: {e}")),
                }
            } else { log("Gagal ambil QR. Cek internet.".into()); }
            let _ = tx.send(Msg::Busy(false));
        });
    }
    fn do_whoami(&mut self) { let tx=self.tx.clone(); std::thread::spawn(move|| whoami(&Self::logger(tx))); }
    fn do_live(&mut self) {
        self.save_cfg(); self.busy = true; self.stop_flag.store(false, Ordering::SeqCst);
        self.live_since = Some(std::time::Instant::now());
        save_scenes(&self.scenes, self.active_scene);
        let mut scene = self.scenes[self.active_scene].clone();
        for src in scene.sources.iter_mut() {
            if src.kind == "url" && src.visible {
                self.log.push(format!("Membuka browser source {} ...", src.url));
                #[cfg(windows)] { let _ = Command::new("cmd").args(["/C","start","",&src.url]).spawn(); }
                if src.window.is_empty() { src.window = "Kebon".into(); }
            }
        }
        if scene.sources.iter().any(|x| x.kind=="url" && x.visible) {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        set_current_scene(scene);
        let tx=self.tx.clone(); let cfg=self.cfg.clone();
        let title=get(&cfg,"title","Live seru hari ini");
        let live_pid=self.live_pid.clone(); let stop_flag=self.stop_flag.clone();
        std::thread::spawn(move || {
            let log=Self::logger(tx.clone());
            let Some((room,stream,push))=create_room(&title,&log) else {
                log("MENTOK: createRoom tidak memberi push_url.".into());
                let _=tx.send(Msg::Busy(false)); return;
            };
            log(format!("Room {room} dibuat. Push mulai..."));
            let (r2,s2,stop2,tx2)=(room.clone(),stream.clone(),stop_flag.clone(),tx.clone());
            std::thread::spawn(move||{
                let log2=Self::logger(tx2.clone());
                while !stop2.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    if stop2.load(Ordering::SeqCst){break;}
                    ping_anchor(&r2,&s2,"2",&log2);
                    let resp=curl_req(&format!("https://webcast.tiktokv.com/webcast/room/info/?room_id={r2}"),None);
                    let users=json_str(&resp,"user_count").unwrap_or_else(||"-".into());
                    let likes=json_str(&resp,"like_count").unwrap_or_else(||"-".into());
                    let _=tx2.send(Msg::Stats(format!("Penonton: {users} · Like: {likes}")));
                }
            });
            run_push(&cfg,&push,&log,&stop_flag,&live_pid);
            stop_flag.store(true,Ordering::SeqCst);
            ping_anchor(&room,&stream,"4",&log);
            log("Live selesai, room ditutup.".into());
            let _=tx.send(Msg::Busy(false));
        });
    }
    fn do_stop(&mut self) {
        self.stop_flag.store(true,Ordering::SeqCst); self.live_since=None;
        if let Some(pid)=*self.live_pid.lock().unwrap() {
            let _=Command::new("taskkill").args(["/PID",&pid.to_string(),"/F"]).output();
            self.log.push("Stop dikirim.".into());
        }
    }
    fn refresh_devices(&mut self) {
        let out=Command::new("powershell").args(["-NoProfile","-Command",
            "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Screen]::AllScreens | ForEach-Object { \"$($_.DeviceName) $($_.Bounds.X),$($_.Bounds.Y),$($_.Bounds.Width),$($_.Bounds.Height) primary=$($_.Primary)\" }"]).output();
        if let Ok(o)=out { self.monitors=String::from_utf8_lossy(&o.stdout).lines().map(|l|l.trim().to_string()).filter(|l|!l.is_empty()).collect(); }
        let out=Command::new("powershell").args(["-NoProfile","-Command",
            "Get-Process | Where-Object {$_.MainWindowTitle} | ForEach-Object {$_.MainWindowTitle}"]).output();
        if let Ok(o)=out { self.windows=String::from_utf8_lossy(&o.stdout).lines().map(|l|l.trim().to_string()).filter(|l|!l.is_empty()).collect(); }
        let out=Command::new(find_ffmpeg()).args(["-hide_banner","-list_devices","true","-f","dshow","-i","dummy"]).output();
        if let Ok(o)=out {
            let text=String::from_utf8_lossy(&o.stderr).to_string();
            self.audio_devices=text.lines().filter(|l|l.contains("(audio)"))
                .filter_map(|l|l.split('"').nth(1).map(|s|s.to_string())).collect();
            self.video_devices=text.lines().filter(|l|l.contains("(video)"))
                .filter_map(|l|l.split('"').nth(1).map(|s|s.to_string())).collect();
        }
        self.log.push(format!("Display: {} · Window: {} · Audio: {}",self.monitors.len(),self.windows.len(),self.audio_devices.len()));
    }
    // Preview scene: satu frame gdigrab via ffmpeg rawvideo (tanpa crate gambar).
    // Hanya saat tidak live supaya tidak makan CPU laptop kentang.
    fn maybe_preview(&mut self) {
        if !self.preview_on || self.busy || self.preview_busy.load(Ordering::SeqCst) { return; }
        if self.last_preview.elapsed() < std::time::Duration::from_millis(1500) { return; }
        self.last_preview = std::time::Instant::now();
        self.preview_busy.store(true, Ordering::SeqCst);
        let cfg = self.cfg.clone(); let tx = self.tx.clone(); let busy = self.preview_busy.clone();
        let scene = self.scenes[self.active_scene].clone();
        std::thread::spawn(move || {
            let (pw, ph) = (360usize, 640usize);
            let a = build_args_scene(&cfg, &scene, "", true);
            let mut cmd = Command::new(find_ffmpeg());
            cmd.args(&a).stdin(Stdio::null()).stderr(Stdio::null());
            #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
            if let Ok(out) = cmd.output() {
                if out.stdout.len() >= pw*ph*3 {
                    let img = egui::ColorImage::from_rgb([pw,ph], &out.stdout[..pw*ph*3]);
                    let _ = tx.send(Msg::Preview(img));
                }
            }
            busy.store(false, Ordering::SeqCst);
        });
    }
}
fn combo(ui:&mut egui::Ui,label:&str,cfg:&mut HashMap<String,String>,key:&str,opts:&[(&str,&str)]) {
    ui.horizontal(|ui|{ ui.label(egui::RichText::new(label).color(MUTED));
        let cur=cfg.get(key).cloned().unwrap_or_default();
        let cur_label=opts.iter().find(|(v,_)|*v==cur).map(|(_,l)|*l).unwrap_or(&cur);
        egui::ComboBox::from_id_salt(key).selected_text(cur_label.to_string()).show_ui(ui,|ui|{
            for (v,l) in opts { if ui.selectable_label(cur==*v,*l).clicked(){ cfg.insert(key.into(),v.to_string()); } }
        });
    });
}
fn section(ui:&mut egui::Ui, title:&str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(title).strong().color(CYAN).size(13.0));
    ui.separator();
}
impl eframe::App for App {
    fn update(&mut self, ctx:&egui::Context, _f:&mut eframe::Frame) {
        while let Ok(m)=self.rx.try_recv(){ match m{
            Msg::Log(s)=>self.log.push(s),
            Msg::Qr(img)=>self.qr_tex=Some(ctx.load_texture("qr",img,egui::TextureOptions::NEAREST)),
            Msg::Busy(b)=>{self.busy=b; if !b {self.live_since=None;}},
            Msg::Stats(s)=>self.stats=s,
            Msg::Preview(img)=>self.preview_tex=Some(ctx.load_texture("preview",img,egui::TextureOptions::LINEAR)),
        }}
        self.maybe_preview();
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        let mut style=(*ctx.style()).clone();
        style.visuals.panel_fill=BG;
        style.visuals.window_fill=BG;
        style.visuals.override_text_color=Some(egui::Color32::WHITE);
        style.visuals.widgets.inactive.bg_fill=PANEL2;
        style.visuals.widgets.hovered.bg_fill=egui::Color32::from_rgb(52,56,72);
        style.visuals.selection.bg_fill=PINK;
        style.visuals.extreme_bg_color=egui::Color32::from_rgb(14,15,24);
        ctx.set_style(style);
        let live=self.live_pid.lock().unwrap().is_some();
        // ---- header kontrol live ----
        egui::TopBottomPanel::top("header").exact_height(58.0)
            .frame(egui::Frame::none().fill(PANEL).inner_margin(10.0)).show(ctx,|ui|{
            ui.horizontal(|ui|{
                ui.label(egui::RichText::new("♪").size(26.0).color(PINK).strong());
                ui.vertical(|ui|{
                    ui.label(egui::RichText::new("TikTok Studio Lite").size(17.0).strong());
                    ui.label(egui::RichText::new("versi Rust · bukan aplikasi resmi TikTok").size(10.0).color(MUTED));
                });
                ui.add_space(18.0);
                if let Some(t)=self.live_since {
                    let s=t.elapsed().as_secs();
                    ui.label(egui::RichText::new(format!("● LIVE {:02}:{:02}:{:02}",s/3600,(s%3600)/60,s%60))
                        .color(PINK).strong().size(15.0));
                } else {
                    ui.label(egui::RichText::new("○ Tidak live").color(MUTED).size(14.0));
                }
                if !self.stats.is_empty(){ ui.label(egui::RichText::new(&self.stats).color(CYAN)); }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                    if live || self.busy {
                        let stop=egui::Button::new(egui::RichText::new("■ Akhiri Live").strong())
                            .fill(egui::Color32::from_rgb(70,74,90)).min_size(egui::vec2(130.0,38.0));
                        if ui.add(stop).clicked(){self.do_stop();}
                        if self.busy && !live { ui.spinner(); }
                    } else {
                        let go=egui::Button::new(egui::RichText::new("▶ GO LIVE").strong().size(15.0))
                            .fill(PINK).min_size(egui::vec2(140.0,38.0));
                        if ui.add(go).clicked(){self.do_live();}
                    }
                });
            });
        });
        // ---- log bawah ----
        egui::TopBottomPanel::bottom("log").exact_height(128.0)
            .frame(egui::Frame::none().fill(PANEL).inner_margin(8.0)).show(ctx,|ui|{
            ui.label(egui::RichText::new("Log").strong().color(CYAN).size(12.0));
            egui::ScrollArea::vertical().stick_to_bottom(true).show(ui,|ui|{
                for line in &self.log{ui.monospace(egui::RichText::new(line).size(11.0).color(MUTED));}
            });
        });
        // ---- panel source kiri ----
        egui::SidePanel::left("source").exact_width(272.0)
            .frame(egui::Frame::none().fill(BG).inner_margin(10.0)).show(ctx,|ui|{
            egui::ScrollArea::vertical().show(ui,|ui|{
            section(ui,"AKUN");
            let accs=self.accounts.clone(); let cur=get(&self.cfg,"account","akun-utama");
            for a in &accs {
                if ui.selectable_label(*a==cur,format!("👤 {a}")).clicked() && *a!=cur { self.switch_account(a.clone()); }
            }
            ui.horizontal(|ui|{ ui.text_edit_singleline(&mut self.new_account);
                if ui.button("+ Akun").clicked() && !self.new_account.trim().is_empty() {
                    let name=self.new_account.trim().replace(' ',"-");
                    let _=std::fs::write(accounts_dir().join(format!("{name}.txt")),"");
                    self.new_account.clear(); self.switch_account(name);
                }});
            ui.horizontal(|ui|{
                if ui.add_enabled(!self.busy,egui::Button::new("Login QR")).clicked(){self.do_qr();}
                if ui.button("Cek Akun").clicked(){self.do_whoami();}
                if ui.button("🗑").on_hover_text("Hapus akun aktif").clicked() {
                    let _=std::fs::remove_file(accounts_dir().join(format!("{cur}.txt")));
                    self.accounts=list_accounts();
                    if let Some(first)=self.accounts.first().cloned(){ self.switch_account(first); }
                }
            });
            if let Some(tex)=&self.qr_tex{ ui.image((tex.id(),egui::vec2(220.0,220.0))); }
            section(ui,"SCENE");
            let scene_names: Vec<String> = self.scenes.iter().map(|s| s.name.clone()).collect();
            for (i, name) in scene_names.iter().enumerate() {
                if ui.selectable_label(i == self.active_scene, format!("🎬 {name}")).clicked() {
                    self.active_scene = i; self.sel_source = 0;
                    save_scenes(&self.scenes, self.active_scene);
                }
            }
            ui.horizontal(|ui|{
                if ui.button("+ Scene").clicked() {
                    let n = self.scenes.len() + 1;
                    self.scenes.push(Scene { name: format!("Scene {n}"), sources: vec![Source::new("desktop")] });
                    self.active_scene = self.scenes.len() - 1; self.sel_source = 0;
                    save_scenes(&self.scenes, self.active_scene);
                }
                if ui.button("🗑 Scene").clicked() && self.scenes.len() > 1 {
                    self.scenes.remove(self.active_scene);
                    if self.active_scene >= self.scenes.len() { self.active_scene = self.scenes.len() - 1; }
                    self.sel_source = 0;
                    save_scenes(&self.scenes, self.active_scene);
                }
            });
            {
                let sc = &mut self.scenes[self.active_scene];
                ui.horizontal(|ui|{ ui.label(egui::RichText::new("Nama:").color(MUTED));
                    ui.text_edit_singleline(&mut sc.name); });
            }
            section(ui,"SOURCE / LAYER");
            ui.label(egui::RichText::new("Urutan = tumpukan layer, bawah ke atas.").size(11.0).color(MUTED));
            let n_src = self.scenes[self.active_scene].sources.len();
            if self.sel_source >= n_src && n_src > 0 { self.sel_source = n_src - 1; }
            for i in 0..n_src {
                let (name, kind, visible) = {
                    let s = &self.scenes[self.active_scene].sources[i];
                    (s.name.clone(), s.kind.clone(), s.visible)
                };
                let icon = match kind.as_str() {
                    "desktop"|"monitor" => "🖥", "window" => "🪟", "url" => "🌐",
                    "image" => "🖼", "text" => "🔤", "camera" => "📷", _ => "▣",
                };
                ui.horizontal(|ui|{
                    if ui.selectable_label(i == self.sel_source, format!("{icon} {name}")).clicked() {
                        self.sel_source = i;
                    }
                    if ui.button(if visible {"👁"} else {"🚫"}).on_hover_text("Tampil / sembunyi").clicked() {
                        self.scenes[self.active_scene].sources[i].visible = !visible;
                        save_scenes(&self.scenes, self.active_scene);
                    }
                    if ui.button("↑").on_hover_text("Naik layer").clicked() && i + 1 < n_src {
                        self.scenes[self.active_scene].sources.swap(i, i + 1);
                        self.sel_source = i + 1;
                        save_scenes(&self.scenes, self.active_scene);
                    }
                    if ui.button("↓").on_hover_text("Turun layer").clicked() && i > 0 {
                        self.scenes[self.active_scene].sources.swap(i, i - 1);
                        self.sel_source = i - 1;
                        save_scenes(&self.scenes, self.active_scene);
                    }
                });
            }
            ui.horizontal_wrapped(|ui|{
                for (kind, label) in [("desktop","+ Display"),("window","+ Window"),("url","+ Browser"),
                                      ("image","+ Gambar"),("text","+ Teks"),("camera","+ Kamera")] {
                    if ui.button(label).clicked() {
                        self.scenes[self.active_scene].sources.push(Source::new(kind));
                        self.sel_source = self.scenes[self.active_scene].sources.len() - 1;
                        save_scenes(&self.scenes, self.active_scene);
                    }
                }
            });
            if ui.button("↻ Muat display / window / audio / kamera").clicked(){self.refresh_devices();}
            if n_src > 0 {
                section(ui,"PROPERTI SOURCE");
                let wins = self.windows.clone();
                let mons = self.monitors.clone();
                let vdevs = self.video_devices.clone();
                let src = &mut self.scenes[self.active_scene].sources[self.sel_source];
                ui.horizontal(|ui|{ ui.label(egui::RichText::new("Nama:").color(MUTED));
                    ui.text_edit_singleline(&mut src.name); });
                ui.checkbox(&mut src.visible, "Tampil di live");
                match src.kind.as_str() {
                    "window" | "url" => {
                        if src.kind == "url" {
                            ui.label(egui::RichText::new("URL browser source:").color(MUTED));
                            ui.text_edit_singleline(&mut src.url);
                        }
                        ui.label(egui::RichText::new("Judul window:").color(MUTED));
                        ui.text_edit_singleline(&mut src.window);
                        if !wins.is_empty() {
                            egui::ComboBox::from_label("Pilih window").selected_text("daftar window").show_ui(ui,|ui|{
                                for w in &wins { if ui.selectable_label(false,w).clicked(){ src.window = w.clone(); } }
                            });
                        }
                    }
                    "monitor" => {
                        if !mons.is_empty() {
                            egui::ComboBox::from_label("Display").selected_text("pilih display").show_ui(ui,|ui|{
                                for m in &mons { if ui.selectable_label(false,m).clicked(){
                                    if let Some(b) = m.split_whitespace().nth(1) {
                                        src.path = b.to_string();
                                    } } }
                            });
                        } else { ui.label(egui::RichText::new("Klik ↻ Muat dulu.").size(11.0).color(MUTED)); }
                    }
                    "image" => {
                        ui.label(egui::RichText::new("Path gambar (PNG/JPG):").color(MUTED));
                        ui.text_edit_singleline(&mut src.path);
                        ui.label(egui::RichText::new("Contoh: C:\\Users\\kamu\\Pictures\\logo.png").size(11.0).color(MUTED));
                    }
                    "text" => {
                        ui.label(egui::RichText::new("Isi teks:").color(MUTED));
                        ui.text_edit_singleline(&mut src.text);
                    }
                    "camera" => {
                        ui.label(egui::RichText::new("Device kamera:").color(MUTED));
                        ui.text_edit_singleline(&mut src.device);
                        if !vdevs.is_empty() {
                            egui::ComboBox::from_label("Kamera").selected_text("pilih kamera").show_ui(ui,|ui|{
                                for d in &vdevs { if ui.selectable_label(false,d).clicked(){ src.device = d.clone(); } }
                            });
                        } else { ui.label(egui::RichText::new("Klik ↻ Muat untuk daftar kamera.").size(11.0).color(MUTED)); }
                    }
                    _ => {}
                }
                ui.label(egui::RichText::new("Posisi & ukuran (% canvas):").color(MUTED));
                ui.add(egui::Slider::new(&mut src.x, 0..=95).text("X"));
                ui.add(egui::Slider::new(&mut src.y, 0..=95).text("Y"));
                ui.add(egui::Slider::new(&mut src.w, 5..=100).text("Lebar"));
                ui.add(egui::Slider::new(&mut src.h, 5..=100).text("Tinggi"));
                if ui.button("🗑 Hapus source ini").clicked() {
                    self.scenes[self.active_scene].sources.remove(self.sel_source);
                    self.sel_source = 0;
                }
                if ui.button("💾 Simpan scene").clicked() {
                    save_scenes(&self.scenes, self.active_scene);
                    self.log.push("Scene tersimpan.".into());
                }
            }
            ui.checkbox(&mut self.preview_on,"Preview scene (mati saat live)");
            });
        });
        // ---- panel kanan: pengaturan + chat ----
        egui::SidePanel::right("kontrol").exact_width(300.0)
            .frame(egui::Frame::none().fill(BG).inner_margin(10.0)).show(ctx,|ui|{
            egui::ScrollArea::vertical().show(ui,|ui|{
            section(ui,"PENGATURAN LIVE");
            ui.label(egui::RichText::new("Judul live:").color(MUTED));
            let mut v=get(&self.cfg,"title","");
            if ui.text_edit_singleline(&mut v).changed(){self.cfg.insert("title".into(),v);}
            combo(ui,"Resolusi:",&mut self.cfg,"res",&[("720x1280","720×1280 portrait"),("1080x1920","1080×1920 portrait"),("1280x720","1280×720 landscape"),("1920x1080","1920×1080 landscape"),("540x960","540×960 hemat")]);
            if let Some(r)=self.cfg.get("res").cloned(){ if let Some((w,h))=r.split_once('x'){
                self.cfg.insert("width".into(),w.into()); self.cfg.insert("height".into(),h.into()); } }
            combo(ui,"FPS:",&mut self.cfg,"fps",&[("24","24"),("30","30"),("60","60")]);
            combo(ui,"Bitrate:",&mut self.cfg,"bitrate",&[("1500k","1500 kbps hemat"),("2500k","2500 kbps"),("4000k","4000 kbps"),("6000k","6000 kbps")]);
            combo(ui,"Encoder:",&mut self.cfg,"encoder",&[("h264_qsv","QuickSync (ringan)"),("libx264","libx264 CPU")]);
            section(ui,"AUDIO MIXER");
            for (label, key_on, key_dev, key_vol) in [
                ("🎤 Microphone","mic_on","mic_device","mic_vol"),
                ("🔊 Suara desktop","desk_on","desk_device","desk_vol"),
            ] {
                let mut on = get(&self.cfg,key_on,"0")=="1";
                if ui.checkbox(&mut on,label).changed() {
                    self.cfg.insert(key_on.into(), if on {"1".into()} else {"0".into()});
                }
                if on {
                    let devs=self.audio_devices.clone();
                    egui::ComboBox::from_id_salt(key_dev).selected_text(get(&self.cfg,key_dev,"pilih device (↻ Muat dulu)")).show_ui(ui,|ui|{
                        for d in &devs{ if ui.selectable_label(false,d).clicked(){self.cfg.insert(key_dev.into(),d.clone());} }
                    });
                    let mut vol: i32 = get(&self.cfg,key_vol,"100").parse().unwrap_or(100);
                    if ui.add(egui::Slider::new(&mut vol,0..=150).text("Volume %")).changed() {
                        self.cfg.insert(key_vol.into(),vol.to_string());
                    }
                }
            }
            ui.label(egui::RichText::new("Mic + desktop dicampur (amix). Suara desktop butuh device loopback (Stereo Mix / virtual-audio-capturer). Keduanya mati = silent.")
                .size(11.0).color(MUTED));
            if ui.button("💾 Simpan config").clicked(){self.save_cfg();self.log.push("Config tersimpan.".into());}
            section(ui,"CHAT & GIFT");
            egui::Frame::none().fill(PANEL).inner_margin(10.0).rounding(8.0).show(ui,|ui|{
                if live {
                    ui.label(egui::RichText::new("● Live berjalan").color(PINK).strong());
                    if !self.stats.is_empty(){ ui.label(&self.stats); }
                } else {
                    ui.label(egui::RichText::new("Belum live.").color(MUTED));
                }
                ui.label(egui::RichText::new("Feed chat/gift penuh belum ada di versi ini. Statistik penonton & like tampil di sini saat live. Untuk live interaktif (Kebon Duren), chat/gift dibaca server Kebon Duren sendiri.")
                    .size(11.0).color(MUTED));
            });
            section(ui,"TENTANG");
            ui.label(egui::RichText::new("TikTok Studio Lite versi Rust: satu exe ±4 MB, tanpa Electron, encode QuickSync. Bukan aplikasi resmi TikTok, pakai dengan risiko akun sendiri.")
                    .size(11.0).color(MUTED));
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Dibuat oleh Moga · github.com/mochmaulana347").size(11.0).color(CYAN).strong());
                ui.label(egui::RichText::new("Telegram @wolfzix · TikTok @schvir")
                .size(11.0).color(MUTED));
            });
        });
        // ---- preview tengah ----
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(egui::Color32::from_rgb(10,11,18)).inner_margin(12.0)).show(ctx,|ui|{
            let avail=ui.available_size();
            let ph=(avail.y-64.0).max(200.0); let pw=(ph*9.0/16.0).min(avail.x-8.0);
            ui.vertical_centered(|ui|{
                egui::Frame::none().fill(egui::Color32::BLACK).rounding(10.0)
                    .stroke(egui::Stroke::new(1.0, if live {PINK} else {PANEL2})).show(ui,|ui|{
                    ui.set_min_size(egui::vec2(pw,ph));
                    if let Some(tex)=&self.preview_tex {
                        ui.image((tex.id(),egui::vec2(pw,ph)));
                    } else {
                        ui.allocate_ui(egui::vec2(pw,ph),|ui|{
                            ui.centered_and_justified(|ui|{
                                ui.label(egui::RichText::new(if self.preview_on {"Memuat preview scene…\n(butuh ffmpeg.exe di sebelah exe)"} else {"Preview mati"})
                                    .color(MUTED).size(13.0));
                            });
                        });
                    }
                });
                ui.add_space(6.0);
                let cap_label=self.scenes[self.active_scene].name.clone();
                ui.label(egui::RichText::new(format!("Scene: {cap_label} ({} layer) · {}×{} · {} fps · {} · {}",
                    self.scenes[self.active_scene].sources.iter().filter(|x|x.visible).count(),
                    get(&self.cfg,"width","720"),get(&self.cfg,"height","1280"),
                    get(&self.cfg,"fps","30"),get(&self.cfg,"bitrate","2500k"),
                    if get(&self.cfg,"encoder","h264_qsv")=="h264_qsv" {"QuickSync"} else {"libx264"}))
                    .color(MUTED).size(12.0));
            });
        });
    }
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let print = |s: String| println!("{s}");
    match arg.as_str() {
        "qr" => {
            if let Some(qr) = fetch_qr(&print) {
                println!("URL QR: {}", qr.index_url);
                if poll_qr(&qr, &print) { whoami(&print); }
            }
        }
        "whoami" => whoami(&print),
        "create" => {
            let cfg = load_config();
            match create_room(&get(&cfg, "title", "Kebon Duren Live"), &print) {
                Some((room, stream, _)) => println!("Room OK {room} {stream}"),
                None => eprintln!("MENTOK createRoom."),
            }
        }
        "live" => {
            let cfg = load_config();
            let title = get(&cfg, "title", "Kebon Duren Live");
            if let Some((room, stream, push)) = create_room(&title, &print) {
                let (r2, s2) = (room.clone(), stream.clone());
                std::thread::spawn(move || loop {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    ping_anchor(&r2, &s2, "2", &|s| println!("{s}"));
                });
                run_push(&cfg, &push, &print, &Arc::new(AtomicBool::new(false)), &Arc::new(Mutex::new(None)));
                ping_anchor(&room, &stream, "4", &print);
            }
        }
        _ => {
            let options = eframe::NativeOptions {
                viewport: egui::ViewportBuilder::default()
                    .with_inner_size([1280.0, 800.0])
                    .with_title("TikTok Studio Lite — Rust"),
                ..Default::default()
            };
            let _ = eframe::run_native("TikTok Studio Lite — Rust", options,
                Box::new(|_cc| Ok(Box::new(App::new()))));
        }
    }
    let _ = std::io::stdout().flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn push_nested() {
        let j = r#"{"status_code":0,"data":{"id_str":"123","stream_id_str":"456","stream_url":{"push_urls":["rtmpq://push-quic.tiktokcdn.com/live/s1?token=abc"],"rtmp_push_url":"rtmp://push-rtmp.tiktokcdn.com/live/s1?pri=1","rtmp_push_url_params":"{}"}}}"#;
        let c = find_push_candidates(j);
        assert!(c.iter().any(|u| u.starts_with("rtmp://push-rtmp")));
        assert!(c.iter().any(|u| u.starts_with("rtmpq://")));
        assert_eq!(json_str(j, "id_str").unwrap(), "123");
    }
    #[test]
    fn set_cookie_parse() {
        let h = "HTTP/2 200\r\nset-cookie: sessionid_ss=ABC; Domain=.tiktokv.com; Path=/; HttpOnly\r\nSet-Cookie: sid_tt=XYZ; Path=/\r\n";
        let p = parse_set_cookies(h);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0], ("sessionid_ss".into(), "ABC".into()));
    }
    #[test]
    fn scene_graph() {
        let mut cfg = HashMap::new();
        cfg.insert("mic_on".into(),"1".into());
        cfg.insert("mic_device".into(),"Mic".into());
        cfg.insert("desk_on".into(),"1".into());
        cfg.insert("desk_device".into(),"Stereo Mix".into());
        let mut txt = Source::new("text"); txt.text = "Halo: dunia".into();
        let scene = Scene { name:"T".into(), sources: vec![Source::new("desktop"), txt] };
        let a = build_args_scene(&cfg,&scene,"rtmp://x/live",false).join(" ");
        assert!(a.contains("overlay=") && a.contains("drawtext") && a.contains("amix=inputs=2"));
        let p = build_args_scene(&cfg,&scene,"",true).join(" ");
        assert!(p.contains("rawvideo") && !p.contains("amix"));
    }
    #[test]
    fn secret_inject() {
        let u = inject_client_secret("https://www.tiktok.com/passport/qrcode/?next_url=https%3A%2F%2Fwww.tiktok.com%2F", "ABCD1234");
        assert!(percent_decode(&u).contains("client_secret=ABCD1234"));
    }
}
