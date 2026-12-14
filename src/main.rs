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
    println!("=== Kebon Live Rust (prototipe ringan) ===");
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
