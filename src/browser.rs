#![allow(dead_code)]
//! Browser source offscreen: render URL di browser headless (Edge/Chrome/Brave/
//! Chromium) TANPA membuka jendela browser user, lalu sajikan frame-nya sebagai
//! stream MJPEG lokal yang bisa jadi input ffmpeg:
//! `ffmpeg -f mjpeg -i http://127.0.0.1:PORT/stream.mjpeg ...`
//!
//! Cara kerja: launch browser `--headless=new --remote-debugging-port=0`,
//! baca `DevToolsActivePort`, buat target lewat HTTP `/json/new`, lalu CDP
//! (WebSocket via tungstenite, sync, tanpa TLS): `Page.enable`,
//! `Emulation.setDeviceMetricsOverride`, `Page.navigate`,
//! `Page.startScreencast` (jpeg). Event `Page.screencastFrame` di-decode
//! base64 jadi frame JPEG terbaru dan di-ack; server MJPEG lokal
//! (std TcpListener) mengirim frame terbaru ke tiap client dengan pacing fps
//! (frame terakhir diulang saat halaman statis supaya ffmpeg tidak kelaparan).
//!
//! Cache global per (url, width, height): panggilan ulang URL yang sama
//! mengembalikan URL MJPEG yang sama tanpa launch browser baru, selama
//! browser-nya masih hidup. `stop_all_browsers()` membunuh semua child.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Error as WsError, Message, WebSocket};

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;
type CacheKey = (String, u32, u32);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------- frame terbaru + sinyal error CDP ----------

struct FrameInner {
    latest: Option<(u64, Arc<Vec<u8>>)>,
    counter: u64,
    error: Option<String>,
}

struct FrameState {
    inner: Mutex<FrameInner>,
    ready: Condvar,
}

impl FrameState {
    fn new() -> Self {
        FrameState {
            inner: Mutex::new(FrameInner { latest: None, counter: 0, error: None }),
            ready: Condvar::new(),
        }
    }

    fn set_frame(&self, jpeg: Vec<u8>) {
        let mut inner = lock(&self.inner);
        inner.counter += 1;
        let counter = inner.counter;
        inner.latest = Some((counter, Arc::new(jpeg)));
        self.ready.notify_all();
    }

    fn set_error(&self, msg: String) {
        let mut inner = lock(&self.inner);
        if inner.error.is_none() {
            inner.error = Some(msg);
        }
        self.ready.notify_all();
    }

    fn latest(&self) -> Option<Arc<Vec<u8>>> {
        lock(&self.inner).latest.as_ref().map(|(_, f)| f.clone())
    }

    /// Tunggu frame pertama sampai deadline; Err bahasa Indonesia kalau
    /// CDP putus duluan atau timeout.
    fn wait_first(&self, deadline: Instant, url: &str) -> Result<(), String> {
        let mut inner = lock(&self.inner);
        loop {
            if inner.latest.is_some() {
                return Ok(());
            }
            if let Some(e) = &inner.error {
                return Err(format!("Browser source gagal: {e}"));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(format!(
                    "Browser source timeout: halaman tidak menghasilkan frame dalam 12 detik (URL: {url}). Periksa URL/koneksi lalu coba lagi."
                ));
            }
            let wait = std::cmp::min(deadline - now, Duration::from_millis(250));
            inner = match self.ready.wait_timeout(inner, wait) {
                Ok((guard, _)) => guard,
                Err(e) => e.into_inner().0,
            };
        }
    }
}

// ---------- satu browser source yang sedang jalan ----------

struct BrowserSource {
    mjpeg_url: String,
    stop: Arc<AtomicBool>,
    frames: Arc<FrameState>,
    child: Mutex<Option<Child>>,
    user_data_dir: PathBuf,
}

impl BrowserSource {
    fn is_alive(&self) -> bool {
        if self.stop.load(Ordering::Relaxed) {
            return false;
        }
        let mut child = lock(&self.child);
        match child.as_mut() {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// Hentikan server MJPEG + thread CDP (lewat flag stop), bunuh child
    /// browser, bersihkan user-data-dir sementara. Aman dipanggil berkali-kali.
    fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut child) = lock(&self.child).take() {
            // Bunuh seluruh pohon proses: renderer/GPU/utility Edge adalah
            // child terpisah; kill() saja meninggalkan mereka jalan (berat
            // dan terasa "Edge kebuka terus").
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let _ = Command::new("taskkill")
                    .args(["/PID", &child.id().to_string(), "/T", "/F"])
                    .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                    .creation_flags(0x0800_0000).status();
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        // File profil kadang masih dikunci sesaat setelah browser mati.
        for _ in 0..5 {
            if std::fs::remove_dir_all(&self.user_data_dir).is_ok()
                || !self.user_data_dir.exists()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn registry() -> &'static Mutex<HashMap<CacheKey, Arc<BrowserSource>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<CacheKey, Arc<BrowserSource>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

// ---------- API publik ----------

/// Pastikan browser source untuk `url` pada ukuran `width`x`height` jalan,
/// kembalikan URL MJPEG lokal `http://127.0.0.1:PORT/stream.mjpeg` untuk
/// input ffmpeg `-f mjpeg -i <url>`. Panggilan ulang (url, width, height)
/// yang sama mengembalikan URL yang sama tanpa launch browser baru.
/// Menunggu frame pertama maks ~12 detik; gagal = Err bahasa Indonesia.
pub fn ensure_browser_source(
    url: &str,
    width: u32,
    height: u32,
    fps: u32,
) -> Result<String, String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("URL browser source masih kosong.".to_string());
    }
    if !(url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("file://")
        || url.starts_with("data:"))
    {
        return Err(format!(
            "URL browser source tidak didukung: {url} (pakai http://, https://, atau file://)."
        ));
    }
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(format!(
            "Ukuran browser source tidak valid: {width}x{height} (harus 1..4096)."
        ));
    }
    let fps = if fps == 0 { 15 } else { fps.min(15) };
    // Hemat: render browser maks sisi terpanjang 960px, ffmpeg upscale ke canvas.
    let (width, height) = {
        let longest = width.max(height);
        if longest > 960 {
            let scale = 960.0 / longest as f64;
            (((width as f64 * scale) as u32).max(160), ((height as f64 * scale) as u32).max(160))
        } else { (width, height) }
    };

    let key: CacheKey = (url.to_string(), width, height);
    // Lock cache dipegang selama launch supaya panggilan bersamaan untuk
    // key yang sama tidak launch dua browser.
    let mut reg = lock(registry());
    if let Some(existing) = reg.get(&key).cloned() {
        if existing.is_alive() {
            return Ok(existing.mjpeg_url.clone());
        }
        reg.remove(&key);
        existing.shutdown();
    }
    let source = create_source(url, width, height, fps)?;
    let mjpeg_url = source.mjpeg_url.clone();
    reg.insert(key, source);
    Ok(mjpeg_url)
}

/// Bunuh semua browser headless yang pernah di-launch modul ini dan kosongkan
/// cache. Server MJPEG-nya ikut berhenti.
pub fn stop_all_browsers() {
    let drained: Vec<Arc<BrowserSource>> = {
        let mut reg = lock(registry());
        reg.drain().map(|(_, v)| v).collect()
    };
    for source in drained {
        source.shutdown();
    }
}

/// Matikan browser yang URL-nya tidak lagi aktif (source dimatikan/dihapus/
/// ganti scene). Dipanggil tiap prepare; kosong = semua browser ditutup.
pub fn retain_only(active_urls: &[String]) {
    let drained: Vec<Arc<BrowserSource>> = {
        let mut reg = lock(registry());
        let keys: Vec<CacheKey> = reg.keys()
            .filter(|k| !active_urls.iter().any(|u| u.trim() == k.0))
            .cloned().collect();
        keys.iter().filter_map(|k| reg.remove(k)).collect()
    };
    for source in drained { source.shutdown(); }
}

// ---------- pembuatan source ----------

fn create_source(url: &str, width: u32, height: u32, fps: u32) -> Result<Arc<BrowserSource>, String> {
    let exe = find_browser().ok_or_else(|| {
        "Browser tidak ditemukan. Install Microsoft Edge, Google Chrome, Brave, atau Chromium, lalu coba lagi."
            .to_string()
    })?;

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Gagal membuka server MJPEG lokal: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Gagal membaca port server MJPEG lokal: {e}"))?
        .port();

    let user_data_dir = unique_temp_dir();
    std::fs::create_dir_all(&user_data_dir).map_err(|e| {
        format!(
            "Gagal membuat folder profil browser sementara ({}): {e}",
            user_data_dir.display()
        )
    })?;

    let source = Arc::new(BrowserSource {
        mjpeg_url: format!("http://127.0.0.1:{port}/stream.mjpeg"),
        stop: Arc::new(AtomicBool::new(false)),
        frames: Arc::new(FrameState::new()),
        child: Mutex::new(None),
        user_data_dir,
    });

    spawn_mjpeg_server(listener, source.frames.clone(), source.stop.clone(), fps);

    match start_browser(&source, &exe, url, width, height) {
        Ok(()) => Ok(source),
        Err(e) => {
            source.shutdown();
            Err(e)
        }
    }
}

fn start_browser(
    source: &Arc<BrowserSource>,
    exe: &PathBuf,
    url: &str,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    cmd.args([
        "--headless=new",
        "--disable-gpu",
        "--hide-scrollbars",
        "--mute-audio",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--autoplay-policy=no-user-gesture-required",
        "--window-position=-32000,-32000",
        "--disable-background-networking",
        "--disable-sync",
        "--disable-translate",
        "--disable-component-update",
        "--disable-domain-reliability",
        "--disable-client-side-phishing-detection",
        "--disable-notifications",
        "--disable-breakpad",
        "--disable-crash-reporter",
        "--no-pings",
        "--metrics-recording-only",
        "--renderer-process-limit=1",
        "--process-per-site",
        "--disk-cache-size=1048576",
        "--media-cache-size=1048576",
        "--js-flags=--max-old-space-size=128",
        "--disable-features=Translate,MediaRouter,OptimizationHints,msEdgeSidebarV2,msUndersideButton,EdgeShopping,msEdgeCollections,msEdgeSplitWindow,msEdgeWorkspaces,StartupBoost,msImplicitSignin,msEdgeCopilot,msEdgeDiscover,msBingChat,WebWidget,msEdgeShoppingSidebar",
        "--disable-background-timer-throttling",
        "--disable-renderer-backgrounding",
        "--disable-backgrounding-occluded-windows",
        &format!("--window-size={width},{height}"),
        "--remote-debugging-port=0",
        "--remote-debugging-address=127.0.0.1",
        &format!("--user-data-dir={}", source.user_data_dir.display()),
    ]);
    #[cfg(target_os = "linux")]
    cmd.args(["--no-sandbox", "--disable-dev-shm-usage"]);
    cmd.arg("about:blank")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: jangan sampai muncul jendela konsol.
        cmd.creation_flags(0x0800_0000);
    }
    let child = cmd.spawn().map_err(|e| {
        format!("Gagal menjalankan browser ({}): {e}", exe.display())
    })?;
    *lock(&source.child) = Some(child);

    let debug_port = wait_devtools_port(source, Duration::from_secs(10))?;
    let ws_url = acquire_target(debug_port)?;

    let (mut ws, _response) = tungstenite::connect(ws_url.as_str()).map_err(|e| {
        format!("CDP gagal: tidak bisa konek WebSocket ke browser: {e}")
    })?;
    if let MaybeTlsStream::Plain(stream) = ws.get_mut() {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = stream.set_nodelay(true);
    }

    cdp_call(&mut ws, 1, "Page.enable", "{}")?;
    cdp_call(
        &mut ws,
        2,
        "Emulation.setDeviceMetricsOverride",
        &format!(
            "{{\"width\":{width},\"height\":{height},\"deviceScaleFactor\":1,\"mobile\":false}}"
        ),
    )?;
    let nav = cdp_call(
        &mut ws,
        3,
        "Page.navigate",
        &format!("{{\"url\":\"{}\"}}", json_escape(url)),
    )?;
    if let Some(error_text) = json_string_field(&nav, "errorText") {
        if !error_text.is_empty() {
            return Err(format!("Gagal membuka URL browser source ({url}): {error_text}"));
        }
    }
    start_screencast(&mut ws, width, height)?;

    spawn_cdp_reader(ws, source.frames.clone(), source.stop.clone());
    source
        .frames
        .wait_first(Instant::now() + Duration::from_secs(12), url)
}

/// Poll file `DevToolsActivePort` di user-data-dir sampai port debug muncul.
fn wait_devtools_port(source: &Arc<BrowserSource>, timeout: Duration) -> Result<u16, String> {
    let port_file = source.user_data_dir.join("DevToolsActivePort");
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(text) = std::fs::read_to_string(&port_file) {
            if let Some(port) = text
                .lines()
                .next()
                .and_then(|l| l.trim().parse::<u16>().ok())
                .filter(|p| *p > 0)
            {
                return Ok(port);
            }
        }
        {
            let mut child = lock(&source.child);
            if let Some(c) = child.as_mut() {
                if let Ok(Some(status)) = c.try_wait() {
                    return Err(format!(
                        "Browser langsung keluar ({status}) sebelum siap. Coba lagi atau periksa instalasi browser."
                    ));
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(
                "Timeout menunggu browser siap (DevToolsActivePort tidak muncul dalam 10 detik)."
                    .to_string(),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Ambil webSocketDebuggerUrl target page yang akan di-screencast: buat
/// target baru lewat `/json/new`; kalau itu gagal, fallback ke page awal
/// (about:blank dari argumen launch) lewat `/json/list`.
fn acquire_target(debug_port: u16) -> Result<String, String> {
    match create_target(debug_port) {
        Ok(ws_url) => Ok(ws_url),
        Err(create_err) => {
            if let Ok(body) = http_request(debug_port, "GET", "/json/list") {
                for object in split_json_objects(&body) {
                    if json_string_field(&object, "type").as_deref() == Some("page") {
                        if let Some(ws_url) =
                            json_string_field(&object, "webSocketDebuggerUrl")
                        {
                            return Ok(ws_url);
                        }
                    }
                }
            }
            Err(create_err)
        }
    }
}

/// Pecah array JSON `[{...},{...}]` jadi string tiap object level atas.
/// Sadar string/escape supaya kurung di dalam string tidak dihitung.
fn split_json_objects(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut objects = Vec::new();
    let mut depth = 0i32;
    let mut start: Option<usize> = None;
    let mut in_string = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => {
                if depth == 1 {
                    start = Some(i);
                }
                depth += 1;
            }
            b'[' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 1 {
                    if let Some(s) = start.take() {
                        objects.push(text[s..=i].to_string());
                    }
                }
            }
            b']' => depth -= 1,
            _ => {}
        }
    }
    objects
}

/// Buat target tab baru lewat HTTP `/json/new` (PUT dulu, GET sebagai
/// fallback untuk browser lama), kembalikan webSocketDebuggerUrl-nya.
fn create_target(debug_port: u16) -> Result<String, String> {
    let mut last_err = String::new();
    for method in ["PUT", "GET"] {
        match http_request(debug_port, method, "/json/new?about:blank") {
            Ok(body) => {
                if let Some(ws_url) = json_string_field(&body, "webSocketDebuggerUrl") {
                    return Ok(ws_url);
                }
                last_err = "balasan /json/new tidak berisi webSocketDebuggerUrl".to_string();
            }
            Err(e) => last_err = e,
        }
    }
    Err(format!(
        "CDP gagal: tidak bisa membuat target tab baru lewat /json/new ({last_err})."
    ))
}

/// HTTP/1.1 sederhana ke DevTools lokal pakai std TcpStream.
fn http_request(port: u16, method: &str, path: &str) -> Result<String, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|e| format!("tidak bisa konek ke DevTools 127.0.0.1:{port}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_nodelay(true);
    // Host harus 127.0.0.1:port, DevTools menolak Host lain (anti DNS-rebinding).
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("gagal mengirim request DevTools: {e}"))?;
    let mut raw = Vec::new();
    match stream.read_to_end(&mut raw) {
        Ok(_) => {}
        Err(e) if raw.is_empty() => {
            return Err(format!("gagal membaca balasan DevTools: {e}"));
        }
        Err(_) => {} // data parsial tetap diproses
    }
    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> Result<String, String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "balasan DevTools tidak valid (header tidak lengkap)".to_string())?;
    let headers = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status: u32 = headers
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if !(200..300).contains(&status) {
        return Err(format!("DevTools membalas HTTP {status}"));
    }
    let body = &raw[split + 4..];
    let body = if headers.to_lowercase().contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    Ok(String::from_utf8_lossy(&body).into_owned())
}

fn dechunk(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = data;
    loop {
        let Some(nl) = rest.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_str = String::from_utf8_lossy(&rest[..nl]).into_owned();
        let size = usize::from_str_radix(size_str.trim().split(';').next().unwrap_or(""), 16)
            .unwrap_or(0);
        if size == 0 {
            break;
        }
        let start = nl + 2;
        let end = std::cmp::min(start + size, rest.len());
        out.extend_from_slice(&rest[start..end]);
        if end + 2 > rest.len() {
            break;
        }
        rest = &rest[end + 2..];
    }
    out
}

// ---------- CDP ----------

fn is_timeout(e: &WsError) -> bool {
    matches!(
        e,
        WsError::Io(io)
            if io.kind() == std::io::ErrorKind::WouldBlock
                || io.kind() == std::io::ErrorKind::TimedOut
    )
}

/// Kirim satu perintah CDP dan tunggu balasannya (event yang menyela
/// diabaikan; screencast belum jalan pada tahap ini).
fn cdp_call(ws: &mut Ws, id: u64, method: &str, params: &str) -> Result<String, String> {
    let msg = format!("{{\"id\":{id},\"method\":\"{method}\",\"params\":{params}}}");
    ws.send(Message::Text(msg.into()))
        .map_err(|e| format!("CDP gagal mengirim {method}: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if Instant::now() >= deadline {
            return Err(format!("CDP timeout menunggu balasan {method}."));
        }
        match ws.read() {
            Ok(Message::Text(text)) => {
                let text = text.as_str();
                // Balasan CDP selalu diawali {"id":...}; event diawali {"method":...}.
                if text.trim_start().starts_with("{\"id\":")
                    && json_i64_field(text, "id") == Some(id as i64)
                {
                    if text.contains("\"error\"") {
                        let detail = json_string_field(text, "message")
                            .unwrap_or_else(|| text.to_string());
                        return Err(format!("CDP gagal pada {method}: {detail}"));
                    }
                    return Ok(text.to_string());
                }
            }
            Ok(Message::Ping(data)) => {
                let _ = ws.send(Message::Pong(data));
            }
            Ok(Message::Close(_)) => {
                return Err(format!(
                    "CDP terputus saat {method}: browser menutup koneksi."
                ));
            }
            Ok(_) => {}
            Err(e) if is_timeout(&e) => continue,
            Err(e) => return Err(format!("CDP gagal membaca balasan {method}: {e}")),
        }
    }
}

/// Mulai screencast, dengan retry khusus error "Not attached to an active
/// page": balasan `Page.navigate` datang sebelum halaman selesai load, dan
/// screencast yang dimulai sebelum load selesai selalu gagal dengan error
/// itu di Chromium headless (terverifikasi empiris). `Page.bringToFront`
/// sebelum tiap percobaan juga wajib. Retry maks ~10 detik.
fn start_screencast(ws: &mut Ws, width: u32, height: u32) -> Result<(), String> {
    let params = format!(
        "{{\"format\":\"jpeg\",\"quality\":80,\"maxWidth\":{width},\"maxHeight\":{height},\"everyNthFrame\":1}}"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut id = 4u64;
    loop {
        id += 1;
        let _ = cdp_call(ws, id, "Page.bringToFront", "{}");
        id += 1;
        match cdp_call(ws, id, "Page.startScreencast", &params) {
            Ok(_) => return Ok(()),
            Err(e) if e.contains("Not attached to an active page") => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "CDP gagal memulai screencast: halaman tidak pernah jadi active page dalam 10 detik ({e})."
                    ));
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Thread pembaca event screencast: simpan frame JPEG terbaru, ack tiap
/// frame (tanpa ack Chrome berhenti mengirim frame berikutnya).
fn spawn_cdp_reader(mut ws: Ws, frames: Arc<FrameState>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let mut next_id: u64 = 100;
        while !stop.load(Ordering::Relaxed) {
            match ws.read() {
                Ok(Message::Text(text)) => {
                    let text = text.as_str();
                    if text.contains("Page.screencastFrame") {
                        if let Some(data) = json_string_field(text, "data") {
                            if let Ok(jpeg) = base64_decode(&data) {
                                if !jpeg.is_empty() {
                                    frames.set_frame(jpeg);
                                }
                            }
                        }
                        if let Some(session_id) = json_i64_field(text, "sessionId") {
                            next_id += 1;
                            let ack = format!(
                                "{{\"id\":{next_id},\"method\":\"Page.screencastFrameAck\",\"params\":{{\"sessionId\":{session_id}}}}}"
                            );
                            if ws.send(Message::Text(ack.into())).is_err() {
                                break;
                            }
                        }
                    }
                }
                Ok(Message::Ping(data)) => {
                    if ws.send(Message::Pong(data)).is_err() {
                        break;
                    }
                }
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(e) if is_timeout(&e) => continue,
                Err(_) => break,
            }
        }
        if !stop.load(Ordering::Relaxed) {
            frames.set_error("Koneksi CDP ke browser terputus.".to_string());
        }
    });
}

// ---------- server MJPEG ----------

fn spawn_mjpeg_server(
    listener: TcpListener,
    frames: Arc<FrameState>,
    stop: Arc<AtomicBool>,
    fps: u32,
) {
    std::thread::spawn(move || {
        let _ = listener.set_nonblocking(true);
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let frames = frames.clone();
                    let stop = stop.clone();
                    std::thread::spawn(move || {
                        handle_mjpeg_client(stream, frames, stop, fps)
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    });
}

fn handle_mjpeg_client(
    mut stream: TcpStream,
    frames: Arc<FrameState>,
    stop: Arc<AtomicBool>,
    fps: u32,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_nodelay(true);

    // Baca request sampai akhir header (ffmpeg mengirim GET /stream.mjpeg).
    let mut request = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        if request.windows(4).any(|w| w == b"\r\n\r\n") || request.len() > 8192 {
            break;
        }
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => request.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    if request.is_empty() {
        return;
    }
    let request_text = String::from_utf8_lossy(&request);
    let path = request_text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or("");
    let path = path.split('?').next().unwrap_or("");
    if path != "/stream.mjpeg" {
        let _ = stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }

    let headers = "HTTP/1.1 200 OK\r\n\
                   Content-Type: multipart/x-mixed-replace; boundary=frame\r\n\
                   Cache-Control: no-cache\r\n\
                   Connection: close\r\n\r\n";
    if stream.write_all(headers.as_bytes()).is_err() {
        return;
    }

    let interval = Duration::from_secs_f64(1.0 / fps as f64);
    let mut next_send = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if next_send > now {
            std::thread::sleep(std::cmp::min(next_send - now, Duration::from_millis(100)));
            continue;
        }
        let Some(frame) = frames.latest() else {
            std::thread::sleep(Duration::from_millis(50));
            next_send = Instant::now();
            continue;
        };
        let part_header = format!(
            "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
            frame.len()
        );
        if stream.write_all(part_header.as_bytes()).is_err()
            || stream.write_all(&frame).is_err()
            || stream.write_all(b"\r\n").is_err()
            || stream.flush().is_err()
        {
            break;
        }
        next_send += interval;
        let now = Instant::now();
        if next_send < now {
            // Tertinggal (client lambat): jangan burst mengejar, mulai lagi
            // dari sekarang supaya pacing fps tetap terjaga.
            next_send = now + interval;
        }
    }
}

// ---------- cari browser ----------

fn find_browser() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("BROWSER_SOURCE_EXE") {
        let path = PathBuf::from(custom.trim());
        if path.is_file() {
            return Some(path);
        }
    }

    #[cfg(windows)]
    {
        let mut bases: Vec<PathBuf> = Vec::new();
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Ok(v) = std::env::var(var) {
                if !v.is_empty() {
                    bases.push(PathBuf::from(v));
                }
            }
        }
        bases.push(PathBuf::from(r"C:\Program Files"));
        bases.push(PathBuf::from(r"C:\Program Files (x86)"));
        // Edge paling akhir: fitur bawaannya paling berat di laptop kentang.
        let subpaths = [
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
        ];
        for sub in subpaths {
            for base in &bases {
                let candidate = base.join(sub);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    #[cfg(windows)]
    let names = ["brave.exe", "chrome.exe", "msedge.exe"];
    #[cfg(not(windows))]
    let names = [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "google-chrome-stable",
        "brave-browser",
        "microsoft-edge",
        "microsoft-edge-stable",
    ];

    if let Ok(path_var) = std::env::var("PATH") {
        for name in names {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn unique_temp_dir() -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "tiktok-studio-lite-browser-{}-{n}-{nanos}",
        std::process::id()
    ))
}

// ---------- base64 (tulis sendiri, tanpa crate) ----------

fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    fn value(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let chars: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let padding = chars.iter().rev().take_while(|&&b| b == b'=').count();
    if padding > 2 {
        return Err("base64 tidak valid: padding '=' kebanyakan".to_string());
    }
    let core = &chars[..chars.len() - padding];
    if core.contains(&b'=') {
        return Err("base64 tidak valid: '=' di tengah data".to_string());
    }
    if core.len() % 4 == 1 {
        return Err("base64 tidak valid: panjang data tidak masuk akal".to_string());
    }

    let mut vals = Vec::with_capacity(core.len());
    for &b in core {
        vals.push(
            value(b).ok_or_else(|| format!("base64 tidak valid: karakter '{}'", b as char))?,
        );
    }

    let mut out = Vec::with_capacity(vals.len() * 3 / 4 + 3);
    let mut chunks = vals.chunks_exact(4);
    for c in &mut chunks {
        let n = ((c[0] as u32) << 18) | ((c[1] as u32) << 12) | ((c[2] as u32) << 6) | c[3] as u32;
        out.push((n >> 16) as u8);
        out.push((n >> 8) as u8);
        out.push(n as u8);
    }
    match chunks.remainder() {
        [] => {}
        [a, b] => {
            let n = ((*a as u32) << 18) | ((*b as u32) << 12);
            out.push((n >> 16) as u8);
        }
        [a, b, c] => {
            let n = ((*a as u32) << 18) | ((*b as u32) << 12) | ((*c as u32) << 6);
            out.push((n >> 16) as u8);
            out.push((n >> 8) as u8);
        }
        _ => unreachable!("sisa chunk base64 hanya bisa 0, 2, atau 3"),
    }
    Ok(out)
}

// ---------- JSON sederhana (string search; data base64 tidak mengandung quote) ----------

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Ambil nilai string field `"key": "..."` pertama. Menangani escape JSON
/// termasuk `\/` dan `\uXXXX` (dengan surrogate pair).
fn json_string_field(text: &str, key: &str) -> Option<String> {
    let pattern = format!("\"{key}\"");
    let after_key = &text[text.find(&pattern)? + pattern.len()..];
    let after_colon = after_key.trim_start().strip_prefix(':')?.trim_start();
    let bytes = after_colon.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    // Jalur cepat: tidak ada escape, ambil apa adanya sampai quote penutup.
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Some(after_colon[1..i].to_string()),
            b'\\' => break,
            _ => i += 1,
        }
    }
    // Jalur lambat: parse escape.
    let mut out: Vec<u8> = Vec::new();
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Some(String::from_utf8_lossy(&out).into_owned()),
            b'\\' => {
                i += 1;
                let esc = *bytes.get(i)?;
                i += 1;
                match esc {
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    b'/' => out.push(b'/'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0C),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'u' => {
                        let hex = |b: &[u8]| -> Option<u32> {
                            std::str::from_utf8(b).ok().and_then(|s| u32::from_str_radix(s, 16).ok())
                        };
                        let mut code = hex(bytes.get(i..i + 4)?)?;
                        i += 4;
                        if (0xD800..0xDC00).contains(&code)
                            && bytes.get(i..i + 2) == Some(b"\\u".as_slice())
                        {
                            if let Some(low) = hex(bytes.get(i + 2..i + 6).unwrap_or(&[])) {
                                if (0xDC00..0xE000).contains(&low) {
                                    code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                    i += 6;
                                }
                            }
                        }
                        let c = char::from_u32(code).unwrap_or('\u{FFFD}');
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                    }
                    _ => return None,
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    None
}

/// Ambil nilai integer field `"key": 123` pertama.
fn json_i64_field(text: &str, key: &str) -> Option<i64> {
    let pattern = format!("\"{key}\"");
    let after_key = &text[text.find(&pattern)? + pattern.len()..];
    let after_colon = after_key.trim_start().strip_prefix(':')?.trim_start();
    let mut end = 0;
    for (idx, b) in after_colon.bytes().enumerate() {
        if b.is_ascii_digit() || (idx == 0 && b == b'-') {
            end = idx + 1;
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    after_colon[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_vectors() {
        assert_eq!(base64_decode("").unwrap(), Vec::<u8>::new());
        assert_eq!(base64_decode("TWFu").unwrap(), b"Man");
        assert_eq!(base64_decode("TWE=").unwrap(), b"Ma");
        assert_eq!(base64_decode("TQ==").unwrap(), b"M");
        assert_eq!(base64_decode("TWE").unwrap(), b"Ma"); // tanpa padding
        assert_eq!(base64_decode("TQ").unwrap(), b"M");
        // Awal file JPEG: FF D8 FF
        assert_eq!(base64_decode("/9j/").unwrap(), vec![0xFF, 0xD8, 0xFF]);
        assert_eq!(
            base64_decode("aGVsbG8sIHdvcmxkIQ==").unwrap(),
            b"hello, world!"
        );
        // Whitespace/newline diabaikan.
        assert_eq!(base64_decode("TW\nFu\r\n").unwrap(), b"Man");
    }

    #[test]
    fn base64_invalid() {
        assert!(base64_decode("T").is_err()); // panjang % 4 == 1
        assert!(base64_decode("TW$u").is_err()); // karakter ilegal
        assert!(base64_decode("T===").is_err()); // padding kebanyakan
        assert!(base64_decode("TW=u").is_err()); // '=' di tengah
    }

    #[test]
    fn json_string_field_parsing() {
        let target = r#"{"id":"ABC","type":"page","webSocketDebuggerUrl":"ws://127.0.0.1:9222/devtools/page/ABC"}"#;
        assert_eq!(
            json_string_field(target, "webSocketDebuggerUrl").as_deref(),
            Some("ws://127.0.0.1:9222/devtools/page/ABC")
        );
        // Escape \/ dan \" dan \uXXXX.
        assert_eq!(
            json_string_field(r#"{"url":"https:\/\/example.com\/a\"b\u0041"}"#, "url").as_deref(),
            Some("https://example.com/a\"bA")
        );
        // Data base64 (tanpa quote) diambil utuh.
        let frame = r#"{"method":"Page.screencastFrame","params":{"data":"/9j/4AAQSkZJRg==","metadata":{"timestamp":1.5},"sessionId":7}}"#;
        assert_eq!(
            json_string_field(frame, "data").as_deref(),
            Some("/9j/4AAQSkZJRg==")
        );
        assert_eq!(json_string_field(frame, "tidakAda"), None);
        assert_eq!(json_string_field(r#"{"id":3}"#, "id"), None); // bukan string
    }

    #[test]
    fn json_i64_field_parsing() {
        let frame = r#"{"method":"Page.screencastFrame","params":{"data":"AAAA","sessionId":42}}"#;
        assert_eq!(json_i64_field(frame, "sessionId"), Some(42));
        assert_eq!(json_i64_field(r#"{"id":3,"result":{}}"#, "id"), Some(3));
        assert_eq!(json_i64_field(r#"{"id":"abc"}"#, "id"), None);
        assert_eq!(json_i64_field(frame, "tidakAda"), None);
    }

    #[test]
    fn json_escape_roundtrip() {
        let url = "https://example.com/?q=\"halo\"&path=C:\\tmp";
        let json = format!("{{\"url\":\"{}\"}}", json_escape(url));
        assert_eq!(json_string_field(&json, "url").as_deref(), Some(url));
    }

    #[test]
    fn split_json_objects_parsing() {
        // Format /json/list asli: pretty-printed, ada kurung di dalam string.
        let list = "[\n   {\n      \"id\": \"AAA\",\n      \"title\": \"a } ] { b\",\n      \"type\": \"page\",\n      \"webSocketDebuggerUrl\": \"ws://127.0.0.1:1/devtools/page/AAA\"\n   },\n   {\n      \"id\": \"BBB\",\n      \"type\": \"service_worker\",\n      \"webSocketDebuggerUrl\": \"ws://127.0.0.1:1/devtools/page/BBB\"\n   }\n]";
        let objects = split_json_objects(list);
        assert_eq!(objects.len(), 2);
        assert_eq!(json_string_field(&objects[0], "type").as_deref(), Some("page"));
        assert_eq!(
            json_string_field(&objects[1], "type").as_deref(),
            Some("service_worker")
        );
        assert!(split_json_objects("[]").is_empty());
    }

    #[test]
    fn http_response_parsing() {
        let ok = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(parse_http_response(ok).unwrap(), "{}");

        let chunked =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n";
        assert_eq!(parse_http_response(chunked).unwrap(), "Wikipedia");

        let method_not_allowed = b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n";
        assert!(parse_http_response(method_not_allowed).is_err());
    }
}
