//! Kebon Live Rust — prototipe streaming paling ringan untuk laptop kentang.
//!
//! Bukan pengganti login TikTok: tanpa stream key, TikTok tidak memberi
//! alamat RTMP publik. App ini murni Rust (std saja, tanpa Electron,
//! tanpa UI web): menangkap jendela browser Kebon Duren, encode
//! QuickSync (fallback x264 veryfast), push RTMP.
//!
//! Konfigurasi: file `kebon-live.txt` di sebelah exe, format key=value:
//!   rtmp=rtmps://...        (alamat ingest dari TikTok/OBS settings)
//!   key=STREAM_KEY          (jangan dibagikan)
//!   window=Kebon Duren      (judul jendela yang ditangkap; kosong=desktop)
//!   audio=                  (nama device dshow, kosong=senyap)
//!   encoder=h264_qsv        (atau libx264)
//!   bitrate=2500k
//!   fps=30

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn load_config() -> HashMap<String, String> {
    let mut cfg = HashMap::new();
    let path = exe_dir().join("kebon-live.txt");
    if let Ok(text) = std::fs::read_to_string(&path) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                cfg.insert(k.trim().to_lowercase(), v.trim().to_string());
            }
        }
    }
    cfg
}

fn ask(prompt: &str) -> String {
    print!("{prompt}");
    let _ = io::stdout().flush();
    let mut s = String::new();
    let _ = io::stdin().lock().read_line(&mut s);
    s.trim().to_string()
}

fn get(cfg: &HashMap<String, String>, key: &str, default: &str) -> String {
    cfg.get(key)
        .filter(|v| !v.is_empty())
        .cloned()
        .unwrap_or_else(|| default.to_string())
}

fn find_ffmpeg() -> String {
    let local = exe_dir().join("ffmpeg.exe");
    if local.exists() {
        return local.to_string_lossy().into_owned();
    }
    "ffmpeg".to_string()
}

fn build_args(cfg: &HashMap<String, String>, rtmp: &str, key: &str) -> Vec<String> {
    let window = get(cfg, "window", "");
    let audio = get(cfg, "audio", "");
    let encoder = get(cfg, "encoder", "h264_qsv");
    let bitrate = get(cfg, "bitrate", "2500k");
    let fps = get(cfg, "fps", "30");

    let mut a: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "info".into(),
        "-f".into(),
        "gdigrab".into(),
        "-framerate".into(),
        fps.clone(),
        "-draw_mouse".into(),
        "0".into(),
        "-i".into(),
        if window.is_empty() {
            "desktop".into()
        } else {
            format!("title={window}")
        },
    ];

    if audio.is_empty() {
        a.extend([
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            "anullsrc=channel_layout=stereo:sample_rate=44100".into(),
        ]);
    } else {
        a.extend([
            "-f".into(),
            "dshow".into(),
            "-i".into(),
            format!("audio={audio}"),
        ]);
    }

    // Portrait 720x1280, jaga aspek, pad hitam, fps tetap.
    let vf = format!(
        "scale=720:1280:force_original_aspect_ratio=decrease,\
         pad=720:1280:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},format=yuv420p"
    );

    a.extend([
        "-vf".into(),
        vf,
        "-c:v".into(),
        encoder.clone(),
        "-b:v".into(),
        bitrate.clone(),
        "-maxrate".into(),
        bitrate.clone(),
        "-bufsize".into(),
        "5000k".into(),
        "-g".into(),
        "60".into(),
        "-r".into(),
        fps,
    ]);
    if encoder == "libx264" {
        a.extend(["-preset".into(), "veryfast".into()]);
    } else {
        a.extend(["-preset".into(), "veryfast".into(), "-async_depth".into(), "1".into()]);
    }
    a.extend([
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "96k".into(),
        "-ar".into(),
        "44100".into(),
        "-f".into(),
        "flv".into(),
        format!("{}/{}", rtmp.trim_end_matches('/'), key),
    ]);
    a
}

fn run_once(ffmpeg: &str, args: &[String]) -> io::Result<i32> {
    let mut child: Child = Command::new(ffmpeg)
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()?;
    let status = child.wait()?;
    Ok(status.code().unwrap_or(-1))
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    match arg.as_str() {
        "qr" => return cmd_qr(),
        "whoami" => return cmd_whoami(),
        "create" => { let cfg = load_config(); let _ = create_room(&get(&cfg, "title", "Kebon Duren Live")); return; }
        "live" => return cmd_live_reverse(&load_config()),
        _ => {}
    }
    println!("=== Kebon Live Rust (prototipe ringan) ===");
    println!("Perintah reverse: qr | whoami | create | live   (tanpa perintah = mode stream key)");
    println!("Tanpa Electron. Tangkap jendela -> QuickSync -> RTMP.");
    println!("Butuh stream key TikTok. Tanpa key, TikTok tidak membuka RTMP.\n");

    let cfg = load_config();
    let mut rtmp = get(&cfg, "rtmp", "");
    if rtmp.is_empty() {
        rtmp = ask("Alamat RTMP ingest (mis. rtmps://...): ");
    }
    let mut key = get(&cfg, "key", "");
    if key.is_empty() {
        key = ask("Stream key (tidak ditampilkan ulang): ");
    }
    if rtmp.is_empty() || key.is_empty() {
        eprintln!("RTMP/key kosong. Isi kebon-live.txt di sebelah exe, lalu jalankan lagi.");
        let _ = ask("Enter untuk keluar...");
        return;
    }

    let ffmpeg = find_ffmpeg();
    let args = build_args(&cfg, &rtmp, &key);
    println!(
        "Encoder {} | {} | jendela '{}'",
        get(&cfg, "encoder", "h264_qsv"),
        get(&cfg, "bitrate", "2500k"),
        get(&cfg, "window", "desktop")
    );
    println!("Mulai push... Ctrl+C untuk berhenti.\n");

    match run_once(&ffmpeg, &args) {
        Ok(0) => println!("Selesai."),
        Ok(code) => {
            eprintln!("ffmpeg berhenti kode {code}.");
            if get(&cfg, "encoder", "h264_qsv") == "h264_qsv" {
                eprintln!("Mencoba fallback libx264 veryfast...");
                let mut cfg2 = cfg.clone();
                cfg2.insert("encoder".into(), "libx264".into());
                let args2 = build_args(&cfg2, &rtmp, &key);
                let _ = run_once(&ffmpeg, &args2);
            }
        }
        Err(e) => {
            eprintln!("ffmpeg tidak ketemu ({e}). Taruh ffmpeg.exe di sebelah exe ini.");
            let _ = ask("Enter untuk keluar...");
        }
    }
}

// ================= REVERSE TOTAL (prototipe eksperimen) =================
// Port parameter dari bridge tiktok-studio-lite (rpc/auth.js, rpc/stream.js).
// BEDA KUNCI: bridge asli menandatangani request lewat electron.ttnet +
// metaSecOV native milik binary resmi TikTok. Di sini request dikirim
// polos via curl.exe bawaan Windows + cookie sesi hasil QR login.
// Server bisa menolak (signed-request wajib) — itu tembok yang sedang
// diuji. Akun sendiri, risiko sendiri. Cookie jar = sesi login, jangan
// dibagikan.

fn jar_path() -> PathBuf { exe_dir().join("kebon-session.txt") }

fn curl_req(url: &str, form: Option<&str>) -> String {
    let jar = jar_path();
    let mut cmd = Command::new("curl");
    cmd.args(["-s", "-L", "--max-time", "30",
        "-A", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        "-H", "Referer: https://www.tiktok.com/ucenter_web/live_studio/login",
        "-b", &jar.to_string_lossy(), "-c", &jar.to_string_lossy()]);
    if let Some(f) = form {
        cmd.args(["-X", "POST", "-H", "Content-Type: application/x-www-form-urlencoded; charset=UTF-8", "--data", f]);
    }
    cmd.arg(url);
    match cmd.output() {
        Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned(),
        Err(e) => format!("{{\"error\":\"curl gagal: {e}\"}}"),
    }
}

/// Ambil nilai string JSON pertama untuk "key":"value" (cukup untuk prototipe).
fn json_str<'a>(json: &'a str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let mut from = 0;
    while let Some(i) = json[from..].find(&pat) {
        let rest = &json[from + i + pat.len()..];
        let rest = rest.trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('"') {
                let mut out = String::new();
                let mut chars = rest.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => { if let Some(n) = chars.next() { out.push(match n { '/' => '/', 'n' => '\n', 't' => '\t', other => other }); } }
                        '"' => return Some(out),
                        _ => out.push(c),
                    }
                }
                return Some(out);
            }
            // angka
            let num: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
            if !num.is_empty() { return Some(num); }
        }
        from += i + pat.len();
    }
    None
}

fn b64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| -> Option<u8> { match c {
        b'A'..=b'Z' => Some(c - b'A'), b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52), b'+' => Some(62), b'/' => Some(63), _ => None } };
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::new();
    for ch in clean.chunks(4) {
        let v: Vec<u8> = ch.iter().filter_map(|&c| val(c)).collect();
        if v.len() >= 2 { out.push((v[0] << 2) | (v[1] >> 4)); }
        if v.len() >= 3 { out.push(((v[1] & 15) << 4) | (v[2] >> 2)); }
        if v.len() >= 4 { out.push(((v[2] & 3) << 6) | v[3]); }
    }
    out
}

fn cmd_qr() {
    let next = "https%3A%2F%2Fwww.tiktok.com";
    let endpoints = [
        format!("https://api16-normal-c-alisg.tiktokv.com/passport/web/get_qrcode/?next={next}&service={next}"),
        format!("https://api.tiktokv.com/passport/web/get_qrcode/?next={next}&service={next}"),
        format!("https://www.tiktok.com/passport/web/get_qrcode/?next={next}"),
    ];
    let mut token = String::new();
    for ep in &endpoints {
        let resp = curl_req(ep, None);
        if let Some(t) = json_str(&resp, "token") {
            token = t;
            if let Some(qr) = json_str(&resp, "qrcode") {
                if !qr.starts_with("http") && qr.len() > 100 {
                    let png = exe_dir().join("kebon-qr.png");
                    let _ = std::fs::write(&png, b64_decode(&qr));
                    println!("QR disimpan: {} (dibuka...)", png.display());
                    let _ = Command::new("cmd").args(["/C", "start", "", &png.to_string_lossy()]).spawn();
                }
            }
            if let Some(u) = json_str(&resp, "qrcode_index_url") { println!("URL QR: {u}"); }
            break;
        } else {
            println!("Endpoint {ep} -> {}", &resp[..resp.len().min(200)]);
        }
    }
    if token.is_empty() { eprintln!("Gagal ambil QR. Kemungkinan request tanpa signed-request ditolak."); return; }
    println!("Scan QR pakai aplikasi TikTok. Menunggu konfirmasi...");
    for i in 0..60 {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let url = format!("https://api16-normal-c-alisg.tiktokv.com/passport/web/check_qrconnect/?token={token}&next={next}&service={next}&multi_login=1");
        let resp = curl_req(&url, None);
        let status = json_str(&resp, "status").unwrap_or_default();
        println!("[{i}] status: {status}");
        if status == "confirmed" {
            println!("Login terkonfirmasi. Cookie sesi di {} — JANGAN dibagikan.", jar_path().display());
            cmd_whoami();
            return;
        }
        if status == "expired" || status == "canceled" { eprintln!("QR {status}. Ulangi perintah qr."); return; }
    }
    eprintln!("Timeout menunggu scan.");
}

fn cmd_whoami() {
    let resp = curl_req("https://www.tiktok.com/passport/web/account/info/", None);
    println!("account/info: {}", &resp[..resp.len().min(600)]);
}

/// create_info + create persis parameter bridge. Kembalikan (room_id, stream_id, push_url).
fn create_room(title: &str) -> Option<(String, String, String)> {
    for host in ["https://webcast.tiktokv.com", "https://webcast16-normal-c-alisg.tiktokv.com"] {
        let ci = curl_req(&format!("{host}/webcast/room/create_info/"), None);
        println!("create_info {host}: {}", &ci[..ci.len().min(300)]);
        let cover = json_str(&ci, "uri").unwrap_or_default();
        let form = format!(
            "title={}&live_studio=1&gen_replay=true&chat_auth=1&gift_auth=1&age_restricted=0&cover_uri={}&close_room_when_close_stream=false&hashtag_id=&game_tag_id=&screenshot_cover_status=1&multi_stream_scene=0&chat_l2=2&star_comment_switch=true&multi_stream_source=1&open_commercial_content_toggle=false&commercial_content_promote_myself=false&commercial_content_promote_third_party=false&rtc_net_enabled=false&visible_scope_type=0",
            title.replace(' ', "+"), cover);
        let resp = curl_req(&format!("{host}/webcast/room/create/"), Some(&form));
        println!("create {host}: {}", &resp[..resp.len().min(1200)]);
        let room = json_str(&resp, "room_id").or_else(|| json_str(&resp, "id")).unwrap_or_default();
        let stream = json_str(&resp, "stream_id").unwrap_or_default();
        // push url bisa bernama push_url / rtmp_push_url / url di dalam stream_url
        let push = ["push_url", "rtmp_push_url", "push_stream_url"].iter()
            .find_map(|k| json_str(&resp, k))
            .or_else(|| {
                let i = resp.find("rtmp")?;
                let s: String = resp[i..].chars().take_while(|c| *c != '"' && *c != ' ').collect();
                Some(s.replace("\\/", "/"))
            }).unwrap_or_default();
        if !push.is_empty() { return Some((room, stream, push)); }
    }
    None
}

fn ping_anchor(room: &str, stream: &str, status: &str) {
    let form = format!("room_id={room}&status={status}&stream_id={stream}");
    let resp = curl_req("https://webcast.tiktokv.com/webcast/room/ping/anchor/", Some(&form));
    println!("ping status={status}: {}", &resp[..resp.len().min(200)]);
}

fn cmd_live_reverse(cfg: &HashMap<String, String>) {
    let title = get(cfg, "title", "Kebon Duren Live");
    let Some((room, stream, push)) = create_room(&title) else {
        eprintln!("\nMENTOK: createRoom tidak memberi push_url.");
        eprintln!("Artinya request polos ditolak signed-request/metasec, atau akun belum boleh live PC.");
        eprintln!("Lihat status_code/message di output create di atas — itu bukti temboknya.");
        return;
    };
    println!("Room {room} stream {stream}\nPush RTMP langsung tanpa engine resmi...");
    // ping berkala selama live
    let (r2, s2) = (room.clone(), stream.clone());
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(30));
        ping_anchor(&r2, &s2, "2");
    });
    let ffmpeg = find_ffmpeg();
    // push url sudah mengandung key; pisah di '/' terakhir untuk build_args
    let (base, key) = push.rsplit_once('/').unwrap_or((push.as_str(), ""));
    let args = build_args(cfg, base, key);
    let _ = run_once(&ffmpeg, &args);
    ping_anchor(&room, &stream, "4");
    println!("Live selesai, room ditutup.");
}
