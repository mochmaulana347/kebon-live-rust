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

fn curl_req(url: &str, form: Option<&str>) -> String {
    let jar = jar_path();
    let full = with_common(url);
    let mut cmd = Command::new("curl");
    cmd.args(["-s", "-L", "--max-time", "30",
        "-A", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        "-H", "Referer: https://www.tiktok.com/ucenter_web/live_studio/login",
        "-H", "sdk_aid: 8311",
        "-b", &jar.to_string_lossy(), "-c", &jar.to_string_lossy()]);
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
        Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned(),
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
struct QrInfo { token: String, index_url: String }

fn fetch_qr(log: &dyn Fn(String)) -> Option<QrInfo> {
    let next = url_encode("https://www.tiktok.com");
    let endpoints = [
        format!("https://api16-normal-c-alisg.tiktokv.com/passport/web/get_qrcode/?next={next}&service={next}"),
        format!("https://api.tiktokv.com/passport/web/get_qrcode/?next={next}&service={next}"),
        format!("https://www.tiktok.com/passport/web/get_qrcode/?next={next}"),
    ];
    for ep in &endpoints {
        let resp = curl_req(ep, None);
        if let (Some(token), Some(index_url)) = (json_str(&resp, "token"), json_str(&resp, "qrcode_index_url")) {
            log(format!("QR didapat dari {}", ep.split('/').nth(2).unwrap_or("")));
            return Some(QrInfo { token, index_url });
        }
        log(format!("Endpoint gagal: {}", &resp[..resp.len().min(220)]));
    }
    None
}

fn poll_qr(token: &str, log: &dyn Fn(String)) -> bool {
    let next = url_encode("https://www.tiktok.com");
    let domains = ["api16-normal-c-alisg.tiktokv.com", "api16-normal-useast5.tiktokv.us",
                   "api16-normal-no1a.tiktokv.eu", "api.tiktokv.com", "www.tiktok.com"];
    for i in 0..60 {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let mut best = String::new();
        for d in domains {
            for path in [
                format!("https://{d}/passport/web/check_qrconnect/?token={}&next={next}&service={next}&multi_login=1", url_encode(token)),
                format!("https://{d}/passport/mobile/check_qrconnect/?token={}&service={next}&multi_login=1", url_encode(token)),
            ] {
                let resp = curl_req(&path, None);
                let st = json_str(&resp, "status").unwrap_or_default();
                let rank = |s: &str| match s { "confirmed" => 5, "scanned" => 4, "expired" | "refuse" | "error" => 3, "new" => 2, _ => 0 };
                if rank(&st) > rank(&best) { best = st.clone(); }
                if st == "confirmed" || st == "scanned" { break; }
            }
            if best == "confirmed" { break; }
        }
        log(format!("[{i}] status QR: {}", if best.is_empty() { "?" } else { &best }));
        match best.as_str() {
            "confirmed" => { log("Login terkonfirmasi. Sesi tersimpan lokal, jangan dibagikan.".into()); return true; }
            "expired" | "refuse" | "error" => { log(format!("QR {best}. Klik Login QR lagi.")); return false; }
            _ => {}
        }
    }
    log("Timeout menunggu scan.".into());
    false
}

fn whoami(log: &dyn Fn(String)) {
    let resp = curl_req("https://www.tiktok.com/passport/web/account/info/", None);
    let name = json_str(&resp, "screen_name")
        .or_else(|| json_str(&resp, "nickname"))
        .or_else(|| json_str(&resp, "username"));
    match name {
        Some(n) => log(format!("Akun login: {n}")),
        None => log(format!("account/info: {}", &resp[..resp.len().min(500)])),
    }
}

// ---------- room / live ----------
fn create_room(title: &str, log: &dyn Fn(String)) -> Option<(String, String, String)> {
    for host in ["https://webcast.tiktokv.com", "https://webcast16-normal-c-alisg.tiktokv.com"] {
        let ci = curl_req(&format!("{host}/webcast/room/create_info/"), None);
        log(format!("create_info: {}", &ci[..ci.len().min(300)]));
        let cover = json_str(&ci, "uri").unwrap_or_default();
        let form = format!(
            "title={}&live_studio=1&gen_replay=true&chat_auth=1&gift_auth=1&age_restricted=0&cover_uri={}&close_room_when_close_stream=false&hashtag_id=&game_tag_id=&screenshot_cover_status=1&multi_stream_scene=0&chat_l2=2&star_comment_switch=true&multi_stream_source=1&open_commercial_content_toggle=false&commercial_content_promote_myself=false&commercial_content_promote_third_party=false&rtc_net_enabled=false&visible_scope_type=0",
            url_encode(title), url_encode(&cover));
        let resp = curl_req(&format!("{host}/webcast/room/create/"), Some(&form));
        log(format!("create: {}", &resp[..resp.len().min(900)]));
        let room = json_str(&resp, "room_id").or_else(|| json_str(&resp, "id")).unwrap_or_default();
        let stream = json_str(&resp, "stream_id").unwrap_or_default();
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
              "-b:v".into(), bitrate.clone(), "-maxrate".into(), bitrate,
              "-bufsize".into(), "5000k".into(), "-g".into(), "60".into(), "-r".into(), fps]);
    if encoder == "libx264" {
        a.extend(["-preset".into(), "veryfast".into()]);
    } else {
        a.extend(["-preset".into(), "veryfast".into(), "-async_depth".into(), "1".into()]);
    }
    a.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "96k".into(), "-ar".into(), "44100".into(),
              "-f".into(), "flv".into(), format!("{}/{}", rtmp.trim_end_matches('/'), key)]);
    a
}

fn spawn_ffmpeg(cfg: &HashMap<String, String>, push: &str, log: &dyn Fn(String)) -> Option<Child> {
    let (base, key) = push.rsplit_once('/').unwrap_or((push, ""));
    let args = build_args(cfg, base, key);
    let mut cmd = Command::new(find_ffmpeg());
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    match cmd.spawn() {
        Ok(mut child) => {
            if let Some(err) = child.stderr.take() {
                let tx_log: Vec<String> = Vec::new();
                drop(tx_log);
                std::thread::spawn(move || {
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        if line.contains("frame=") || line.contains("error") || line.contains("Error") {
                            eprintln!("[ffmpeg] {line}");
                        }
                    }
                });
            }
            log("ffmpeg jalan, push RTMP...".into());
            Some(child)
        }
        Err(e) => { log(format!("ffmpeg tidak ketemu ({e}). Taruh ffmpeg.exe di sebelah exe ini.")); None }
    }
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
            window: get(&cfg, "window", "Kebon Duren"),
            busy: false,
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
                        if poll_qr(&qr.token, &log) { whoami(&log); }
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
                    std::thread::sleep(std::time::Duration::from_secs(30));
                    if !stop2.load(Ordering::SeqCst) { ping_anchor(&r2, &s2, "2", &log2); }
                }
            });
            if let Some(mut child) = spawn_ffmpeg(&cfg, &push, &log) {
                *live_pid.lock().unwrap() = Some(child.id());
                let _ = tx.send(Msg::LivePid(Some(child.id())));
                let _ = child.wait();
                *live_pid.lock().unwrap() = None;
                let _ = tx.send(Msg::LivePid(None));
            }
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
                ui.label("Jendela ditangkap:");
                ui.text_edit_singleline(&mut self.window);
            });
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
                if poll_qr(&qr.token, &print) { whoami(&print); }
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
                    std::thread::sleep(std::time::Duration::from_secs(30));
                    ping_anchor(&r2, &s2, "2", &|s| println!("{s}"));
                });
                if let Some(mut child) = spawn_ffmpeg(&cfg, &push, &print) {
                    let _ = child.wait();
                }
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
