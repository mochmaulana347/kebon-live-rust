# Kebon Live Rust — prototipe

Streaming paling ringan buat laptop kentang: Rust murni (std saja),
tanpa Electron, tanpa Studio. Tangkap jendela browser Kebon Duren →
encode QuickSync → push RTMP 720x1280 30fps.

## Batas jujur

- **Butuh stream key TikTok.** Tanpa key, TikTok tidak membuka alamat
  RTMP publik. Login QR + buat room tanpa key memakai protokol tertutup
  Studio (signed request, metasec, session cookie, MediaSDK) — itulah
  kenapa tiktok-studio-lite tetap menjalankan engine resmi TikTok.
  Rust murni tidak bisa menggantikan itu secara sah/stabil.
- Chat/gift tetap dibaca server Kebon Duren sendiri, bukan app ini.
- Audio: isi `audio=` nama device DirectShow bila ada virtual cable;
  kosong = senyap.

## Pakai

1. Taruh `ffmpeg.exe` di sebelah `kebon-live-rust.exe`.
2. Buat `kebon-live.txt` di sebelah exe:

```
rtmp=rtmps://alamat-ingest-dari-tiktok
key=STREAM_KEY_KAMU
window=Kebon Duren
encoder=h264_qsv
bitrate=2500k
fps=30
```

3. Buka Kebon Duren di browser (judul jendela mengandung "Kebon Duren"),
   jalankan exe. Ctrl+C berhenti.
4. Encoder QuickSync gagal → otomatis fallback libx264 veryfast.

Stream key jangan dibagikan ke siapa pun, termasuk chat.

## Reverse total (v0.2.0, eksperimen, risiko akun sendiri)

Port parameter bridge tiktok-studio-lite ke Rust murni, tanpa Electron/
MediaSDK: QR login passport, cookie jar lokal, create_info + createRoom
persis form bridge, ping anchor, push RTMP ffmpeg QuickSync.

```
kebon-live-rust.exe qr      # scan QR TikTok, sesi tersimpan lokal
kebon-live-rust.exe whoami  # cek akun
kebon-live-rust.exe create  # tes buat room, lihat push_url/status
kebon-live-rust.exe live    # buat room + langsung push jendela Kebon
```

Tembok yang diuji: bridge asli menandatangani request lewat
electron.ttnet + metaSecOV native binary resmi. Prototipe ini mengirim
request polos via curl.exe. Kalau server menolak signed-request,
`create` berhenti dengan status_code/message sebagai bukti — di titik
itu reverse total mentok tanpa binary resmi. `kebon-session.txt` berisi
cookie login: jangan dibagikan, hapus untuk logout.

## GUI (v0.3.0)

Double-click exe = GUI: tombol **Login QR** (QR tampil, scan HP),
**Cek Akun**, **Buat Room**, **Go Live**, **Stop**, log di bawah.
Judul live dan jendela yang ditangkap bisa diedit di GUI.

Perbaikan QR: request passport sekarang membawa parameter bridge lengkap
(`aid=8311`, `app_name=tiktok_live_studio`, `channel=studio`,
`device_platform=windows`, versi 1.41.2, `device_id`/`install_id`
persisten di `kebon-device.txt`). Tanpa itu passport balas
`error_code 3 Enter the correct parameter`. Teruji: QR + token keluar,
polling status `new`.

## v0.4.0 — fix sesi QR + push_url

- Cookie sesi dikelola sendiri dan disinkron antar semua domain assurance
  (tiktok.com, tiktokv.com/.us/.eu, tiktokw) persis bridge; jar curl lama
  menyimpan per-domain sehingga `account/info` di www.tiktok.com bilang
  "session expired" padahal baru scan. `sessionid` disintesis dari
  `sessionid_ss`, `uid_tt` dari `uid_tt_ss`, sesi bagus tidak ditimpa kosong,
  format jar lama tetap terbaca.
- `client_secret` disuntik ke QR seperti bridge; polling web+mobile semua
  domain, winner client_secret cocok, `redirect_url` diikuti.
- `createRoom` mem-parse `data.stream_url.push_urls[]` / `rtmp_push_url`
  bersarang (utamakan `rtmp://` untuk ffmpeg, bukan `rtmpq://`), log ringkas
  `status_code`/`message` saja, push_url dipakai utuh termasuk query token.

## v1.0 Alat Live Utuh
- Multi-akun: sesi terpisah di folder `accounts/`, tambah/hapus/pilih akun, Login QR per akun. Sesi lama otomatis jadi `akun-utama`.
- Config tersimpan `kebon-live.txt`: judul, resolusi, fps, bitrate, encoder QuickSync/libx264, audio silent/mic/desktop-loopback.
- Capture: seluruh desktop, display/monitor pilihan, window pilihan, browser source URL lokal (dibuka di browser lalu window-nya ditangkap).
- Statistik durasi + penonton/like, log, GO LIVE/STOP jelas.
- Chat/gift feed penuh belum ada; statistik penonton/like dari room info. Chat/gift tetap dibaca server Kebon Duren.
