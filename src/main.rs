#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Kebon Live Rust — GUI simple + reverse prototipe.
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

fn jar_path() -> PathBuf { exe_dir().join("kebon-session.txt") }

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
    let mut text = String::from("# Kebon Live Rust session - JANGAN DIBAGIKAN\n");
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

fn build_args(cfg: &HashMap<String, String>, rtmp: &str, key: &str) -> Vec<String> {
    let window = get(cfg, "window", "");
    let audio = get(cfg, "audio", "");
    let encoder = get(cfg, "encoder", "h264_qsv");
    let bitrate = get(cfg, "bitrate", "2500k");
    let fps = get(cfg, "fps", "30");
    let mut a: Vec<String> = vec![
        "-hide_banner".into(), "-loglevel".into(), "info".into(),
        "-f".into(), "gdigrab".into(), "-framerate".into(), fps.clone(),
        "-draw_mouse".into(), "0".into(), "-i".into(),
        if window.is_empty() { "desktop".into() } else { format!("title={window}") },
    ];
    if audio.is_empty() {
        a.extend(["-f".into(), "lavfi".into(), "-i".into(),
                  "anullsrc=channel_layout=stereo:sample_rate=44100".into()]);
    } else {
        a.extend(["-f".into(), "dshow".into(), "-i".into(), format!("audio={audio}")]);
    }
    let vf = format!("scale=720:1280:force_original_aspect_ratio=decrease,pad=720:1280:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},format=yuv420p");
    a.extend(["-vf".into(), vf, "-c:v".into(), encoder.clone(),
              "-profile:v".into(), "main".into(), "-bf".into(), "0".into(),
              "-b:v".into(), bitrate.clone(), "-maxrate".into(), bitrate,
              "-bufsize".into(), "5000k".into(), "-g".into(), "60".into(),
              "-keyint_min".into(), "60".into(), "-sc_threshold".into(), "0".into(),
              "-r".into(), fps]);
    if encoder == "libx264" {
        a.extend(["-preset".into(), "veryfast".into()]);
    } else {
        a.extend(["-preset".into(), "veryfast".into(), "-async_depth".into(), "1".into()]);
    }
    a.extend(["-c:a".into(), "aac".into(), "-profile:a".into(), "aac_low".into(),
              "-b:a".into(), "96k".into(), "-ar".into(), "44100".into(), "-ac".into(), "2".into(),
              "-shortest".into(), "-flvflags".into(), "no_duration_filesize".into(),
              "-f".into(), "flv".into(),
              if key.is_empty() { rtmp.to_string() } else { format!("{}/{}", rtmp.trim_end_matches('/'), key) }]);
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
fn run_ffmpeg_once(cfg: &HashMap<String,String>, push: &str, log: &dyn Fn(String),
                   live_pid: &Arc<Mutex<Option<u32>>>) -> (bool, u64, Vec<String>) {
    let args = build_args(cfg, push, "");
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
    let window = get(cfg, "window", "");
    let mut attempts: Vec<(String,String,String)> = Vec::new(); // (label, window, encoder)
    if !window.is_empty() {
        attempts.push((format!("jendela '{window}' + QuickSync"), window.clone(), "h264_qsv".into()));
        attempts.push((format!("jendela '{window}' + libx264"), window.clone(), "libx264".into()));
    }
    attempts.push(("seluruh desktop + QuickSync".into(), String::new(), "h264_qsv".into()));
    attempts.push(("seluruh desktop + libx264".into(), String::new(), "libx264".into()));
    let mut all: Vec<(String,String,String,String)> = Vec::new();
    for (pi,push) in pushes.iter().enumerate() {
        for (label,win,enc) in &attempts {
            all.push((format!("kandidat{} {label}", pi+1), win.clone(), enc.clone(), push.clone()));
        }
    }
    let attempts = all;
    for (i,(label,win,enc,push)) in attempts.iter().enumerate() {
        if stop.load(Ordering::SeqCst) { log("Live dihentikan user.".into()); return; }
        let mut c = cfg.clone();
        c.insert("window".into(), win.clone());
        c.insert("encoder".into(), enc.clone());
        log(format!("Push cara {}: {label}...", i+1));
        let (ok, secs, lines) = run_ffmpeg_once(&c, push, log, live_pid);
        if stop.load(Ordering::SeqCst) { log("Live dihentikan user.".into()); return; }
        if secs >= 20 {
            // Sempat live cukup lama lalu putus: jangan ganti cara diam-diam
            log(format!("ffmpeg berhenti setelah {secs} detik. Penyebab: {}. Room ditutup; Go Live lagi untuk live ulang.", classify_ffmpeg(&lines)));
            return;
        }
        log(format!("Cara {} gagal cepat ({secs} detik): {}.{}", i+1, classify_ffmpeg(&lines),
            if i+1 < attempts.len() { " Coba cara berikutnya, room tetap terbuka..." } else { "" }));
        let _ = ok;
    }
    log("Semua cara push gagal. Room ditutup. Perbaiki penyebab di log di atas lalu Go Live lagi.".into());
}

// ---------- GUI ----------
enum Msg { Log(String), Qr(egui::ColorImage), Busy(bool), LivePid(Option<u32>) }

struct App {
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    log: Vec<String>,
    qr_tex: Option<egui::TextureHandle>,
    title: String,
    window: String,
    busy: bool,
    windows: Vec<String>,
    live_pid: Arc<Mutex<Option<u32>>>,
    stop_flag: Arc<AtomicBool>,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        let cfg = load_config();
        Self {
            rx, tx,
            log: vec!["Kebon Live Rust — klik Login QR, scan pakai HP.".into(),
                      "ffmpeg.exe taruh di sebelah exe ini.".into()],
            qr_tex: None,
            title: get(&cfg, "title", "Kebon Duren Live"),
            window: get(&cfg, "window", ""),
            busy: false,
            windows: Vec::new(),
            live_pid: Arc::new(Mutex::new(None)),
            stop_flag: Arc::new(AtomicBool::new(false)),
        }
    }
    fn logger(tx: Sender<Msg>) -> impl Fn(String) {
        move |s| { let _ = tx.send(Msg::Log(s)); }
    }
    fn do_qr(&mut self) {
        self.busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let log = Self::logger(tx.clone());
            if let Some(qr) = fetch_qr(&log) {
                match qrcode::QrCode::new(qr.index_url.as_bytes()) {
                    Ok(code) => {
                        let w = code.width();
                        let colors = code.to_colors();
                        let scale = 6usize; let quiet = 4usize;
                        let size = (w + quiet * 2) * scale;
                        let mut px = vec![255u8; size * size * 4];
                        for y in 0..w { for x in 0..w {
                            if colors[y * w + x] == qrcode::Color::Dark {
                                for dy in 0..scale { for dx in 0..scale {
                                    let px_x = (x + quiet) * scale + dx;
                                    let px_y = (y + quiet) * scale + dy;
                                    let i = (px_y * size + px_x) * 4;
                                    px[i] = 0; px[i + 1] = 0; px[i + 2] = 0;
                                } }
                            }
                        } }
                        let _ = tx.send(Msg::Qr(egui::ColorImage::from_rgba_unmultiplied([size, size], &px)));
                        log("Scan QR di atas pakai aplikasi TikTok.".into());
                        if poll_qr(&qr, &log) { whoami(&log); }
                    }
                    Err(e) => log(format!("QR gagal dibuat: {e}")),
                }
            } else {
                log("Gagal ambil QR. Cek internet, coba lagi.".into());
            }
            let _ = tx.send(Msg::Busy(false));
        });
    }
    fn do_whoami(&mut self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || whoami(&Self::logger(tx)));
    }
    fn do_create(&mut self) {
        self.busy = true;
        let tx = self.tx.clone();
        let title = self.title.clone();
        std::thread::spawn(move || {
            let log = Self::logger(tx.clone());
            match create_room(&title, &log) {
                Some((room, stream, _push)) => log(format!("Room OK: {room} stream {stream} (push_url disembunyikan)")),
                None => log("MENTOK: createRoom tidak memberi push_url. Lihat status_code/message di log.".into()),
            }
            let _ = tx.send(Msg::Busy(false));
        });
    }
    fn do_live(&mut self) {
        self.busy = true;
        self.stop_flag.store(false, Ordering::SeqCst);
        let tx = self.tx.clone();
        let title = self.title.clone();
        let window = self.window.clone();
        let live_pid = self.live_pid.clone();
        let stop_flag = self.stop_flag.clone();
        std::thread::spawn(move || {
            let log = Self::logger(tx.clone());
            let mut cfg = load_config();
            cfg.insert("window".into(), window);
            let Some((room, stream, push)) = create_room(&title, &log) else {
                log("MENTOK: createRoom tidak memberi push_url, live batal.".into());
                let _ = tx.send(Msg::Busy(false));
                return;
            };
            log(format!("Room {room} dibuat. Mulai push..."));
            let (r2, s2, stop2, tx2) = (room.clone(), stream.clone(), stop_flag.clone(), tx.clone());
            std::thread::spawn(move || {
                let log2 = Self::logger(tx2);
                while !stop2.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    if !stop2.load(Ordering::SeqCst) { ping_anchor(&r2, &s2, "2", &log2); }
                }
            });
            run_push(&cfg, &push, &log, &stop_flag, &live_pid);
            let _ = tx.send(Msg::LivePid(None));
            stop_flag.store(true, Ordering::SeqCst);
            ping_anchor(&room, &stream, "4", &log);
            log("Live selesai, room ditutup.".into());
            let _ = tx.send(Msg::Busy(false));
        });
    }
    fn do_stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(pid) = *self.live_pid.lock().unwrap() {
            let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).output();
            self.log.push("Stop dikirim ke ffmpeg.".into());
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(s) => self.log.push(s),
                Msg::Qr(img) => self.qr_tex = Some(ctx.load_texture("qr", img, egui::TextureOptions::NEAREST)),
                Msg::Busy(b) => self.busy = b,
                Msg::LivePid(_) => {}
            }
        }
        if self.busy { ctx.request_repaint_after(std::time::Duration::from_millis(300)); }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Kebon Live Rust");
            ui.label("Live Kebon Duren tanpa Studio. Login QR → Go Live.");
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.busy, egui::Button::new("Login QR")).clicked() { self.do_qr(); }
                if ui.button("Cek Akun").clicked() { self.do_whoami(); }
                if ui.add_enabled(!self.busy, egui::Button::new("Buat Room")).clicked() { self.do_create(); }
            });
            ui.horizontal(|ui| {
                ui.label("Judul live:");
                ui.text_edit_singleline(&mut self.title);
            });
            ui.horizontal(|ui| {
                ui.label("Jendela (kosong=desktop):");
                ui.text_edit_singleline(&mut self.window);
                if ui.button("Daftar Jendela").clicked() {
                    let out = Command::new("powershell").args(["-NoProfile","-Command",
                        "Get-Process | Where-Object {$_.MainWindowTitle} | ForEach-Object {$_.MainWindowTitle}"])
                        .output();
                    if let Ok(o) = out {
                        self.windows = String::from_utf8_lossy(&o.stdout).lines()
                            .map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
                    }
                }
            });
            if !self.windows.is_empty() {
                let wins = self.windows.clone();
                egui::ComboBox::from_label("Pilih jendela")
                    .selected_text(if self.window.is_empty() { "desktop".into() } else { self.window.clone() })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.window, String::new(), "desktop (seluruh layar)");
                        for w in &wins { ui.selectable_value(&mut self.window, w.clone(), w); }
                    });
            }
            ui.horizontal(|ui| {
                let live = self.live_pid.lock().unwrap().is_some();
                if ui.add_enabled(!self.busy && !live, egui::Button::new("▶ Go Live")).clicked() { self.do_live(); }
                if ui.add_enabled(live, egui::Button::new("■ Stop")).clicked() { self.do_stop(); }
                if self.busy { ui.spinner(); }
            });
            if let Some(tex) = &self.qr_tex {
                ui.image((tex.id(), egui::vec2(240.0, 240.0)));
            }
            ui.separator();
            egui::ScrollArea::vertical().stick_to_bottom(true).max_height(260.0).show(ui, |ui| {
                for line in &self.log { ui.monospace(line); }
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
                    .with_inner_size([460.0, 640.0])
                    .with_title("Kebon Live Rust"),
                ..Default::default()
            };
            let _ = eframe::run_native("Kebon Live Rust", options,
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
    fn secret_inject() {
        let u = inject_client_secret("https://www.tiktok.com/passport/qrcode/?next_url=https%3A%2F%2Fwww.tiktok.com%2F", "ABCD1234");
        assert!(percent_decode(&u).contains("client_secret=ABCD1234"));
    }
}
