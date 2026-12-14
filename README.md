# TikTok Studio Lite (Rust) v1.5.2 — versi simple

Balik ke fondasi v0.6/v1.0 yang terbukti lancar live. Tanpa scene berlapis,
tanpa preview, tanpa browser offscreen, tanpa mixer — itu sumber errornya.

Yang ada: multi-akun login QR, judul, resolusi/fps/bitrate/encoder,
capture display/window, **crop atas/bawah/kiri/kanan (px) + tombol Preset Antrian** untuk membuang bar tab/address browser tanpa F11,
audio silent/mic, auto-update dari GitHub Releases, kredit Moga
(Telegram @wolfzix · TikTok @schvir). Bukan aplikasi resmi TikTok.

Cara pakai: taruh ffmpeg.exe di sebelah exe (atau biarkan dicari otomatis),
Login QR, pilih capture, atur crop atas bila perlu, GO LIVE.

---
# TikTok Studio Lite — versi Rust

Alat live TikTok paling ringan buat laptop kentang: **satu exe ±4 MB, Rust
murni, tanpa Electron**, encode QuickSync. UI-nya layout OBS Lite yang jelas: kiri Akun/Scene/Source, tengah
Preview besar, kanan Properti/Pengaturan/Audio, tombol besar tapi jauh lebih ringan — cocok untuk laptop lama seperti
ThinkPad T480.

> **Penting:** ini **bukan aplikasi resmi TikTok** dan tidak berafiliasi
> dengan TikTok/ByteDance. Nama "TikTok Studio Lite" hanya menggambarkan
> fungsinya sebagai pengganti ringan LIVE Studio. Pakai dengan risiko akun
> sendiri (termasuk risiko pembatasan/ban).

**Dibuat oleh Moga** · [github.com/mochmaulana347](https://github.com/mochmaulana347)
— ide, uji live di laptop kentang, dan rilis oleh Moga (mochmaulana347).
Telegram **@wolfzix** · TikTok **@schvir**

## Fitur

- **Login QR** langsung dari aplikasi, tanpa stream key.
- **Multi akun**: gonta-ganti akun, sesi tersimpan terpisah per akun.
- **Scene & layer ala OBS Lite**: banyak scene, source bertumpuk
  (display/window/browser/gambar/teks/kamera), susun urutan layer,
  tampil/sembunyi, posisi & ukuran persen canvas.
- **Audio mixer**: mic + suara desktop dicampur, volume per channel.
- **Preview scene** hasil komposit layer di tengah, mirip LIVE Studio.
- **Source / scene**: seluruh desktop, display/monitor pilihan, window
  pilihan, browser source URL lokal (mis. `http://127.0.0.1:8770`).
- **Pengaturan live**: judul, resolusi portrait/landscape/hemat, FPS,
  bitrate, encoder QuickSync/libx264, audio silent/mic/desktop-loopback.
- **Statistik** durasi live, penonton, dan like.
- **Source persis, tanpa fallback diam-diam** (v1.3.0): window/browser
  dikunci ke judul window persis sebelum room dibuat. Kalau source tidak
  ketemu, GO LIVE batal dengan alasan jelas — tidak tiba-tiba merekam
  seluruh layar. Fallback hanya encoder QuickSync/libx264 dan kandidat
  push URL, scene-nya tetap scene pilihanmu.
- **Tanpa Studio resmi**: tidak menjalankan Electron/MediaSDK TikTok.

## Cara install

1. Download `tiktok-studio-lite.exe` dari halaman **Releases** repo ini.
2. **ffmpeg dicari otomatis** (v1.4.1): sebelah exe, folder induk, PATH,
   `C:\ffmpeg`, scoop/chocolatey/winget, sampai memindai
   Downloads/Desktop/Documents — ffmpeg yang sudah ada di folder proyek
   lain akan ketemu sendiri. Status dan path yang dipakai tampil di panel
   **FFMPEG** dan log.
3. Kalau tetap tidak ketemu, isi **path manual** di panel FFMPEG (file
   `ffmpeg.exe` atau foldernya) lalu klik **Simpan & Tes ffmpeg**, atau
   klik **Unduh ffmpeg Otomatis** dan aplikasi memasangnya di sebelah exe.
4. Double-click `tiktok-studio-lite.exe`. Kalau Windows SmartScreen
   muncul, klik **More info → Run anyway** (exe belum ditandatangani).

Tidak perlu install apa pun lagi. `curl.exe` sudah bawaan Windows 10/11.

## Tutorial pakai

### 1. Login QR

1. Di panel kiri **AKUN**, klik **Login QR**.
2. QR muncul di aplikasi. Scan pakai aplikasi TikTok di HP, lalu
   konfirmasi login di HP.
3. Log menampilkan `Login terkonfirmasi` dan nama akun. Klik **Cek Akun**
   kapan pun untuk memastikan sesi masih aktif.

Sesi login tersimpan lokal di folder `accounts/` di sebelah exe.
**Jangan bagikan folder/file sesi itu ke siapa pun** — isinya cookie
login akunmu. Hapus file sesi akun untuk logout.

### 2. Gonta-ganti akun

- Klik **+ Akun**, beri nama (mis. `akun-jualan`), lalu **Login QR**
  untuk akun itu.
- Klik nama akun di daftar untuk berpindah; tiap akun punya sesi sendiri.
- Tombol 🗑 menghapus akun aktif (beserta sesinya).
- Sesi lama dari versi sebelumnya otomatis menjadi `akun-utama`.

### 3. Scene & source layer (ala OBS)

Panel kiri **SCENE**: buat banyak scene (mis. Scene Utama, Scene Browser),
klik untuk berpindah. **SOURCE / LAYER**: tambah source dengan tombol
`+ Display`, `+ Window`, `+ Browser`, `+ Gambar`, `+ Teks`, `+ Kamera`.
Urutan daftar = tumpukan layer dari bawah ke atas; tombol ↑ ↓ menyusun
layer, 👁 tampil/sembunyi. Klik source untuk properti: nama, judul
window/URL/path gambar/isi teks/device kamera, dan slider posisi X/Y
serta lebar/tinggi dalam persen canvas — mis. kamera kecil di pojok
bawah, logo gambar di pojok atas, teks judul di bawah. Klik
**💾 Simpan scene**; scene tersimpan di `scenes.txt` di sebelah exe.
Preview di tengah adalah hasil komposit layer yang sebenarnya.

### 4. Pilih source dasar

Di panel kiri **SOURCE / SCENE**:

| Source | Kapan dipakai |
| --- | --- |
| 🖥 Seluruh desktop | Paling gampang, tangkap semua layar |
| 🖵 Display pilihan | Dua monitor, live hanya satu layar |
| 🪟 Window pilihan | Satu aplikasi saja (game, browser, OBS) |
| 🌐 Browser source | URL lokal seperti Kebon Duren `http://127.0.0.1:8770` |

Klik **↻ Muat display / window / audio** dulu supaya daftar display,
window, dan device audio terisi, lalu pilih dari dropdown.

Catatan browser source (v1.4.0): halaman dirender **offscreen di dalam
aplikasi** seperti Browser Source OBS — browser kamu tidak dibuka dan
tidak ada window yang muncul. Syaratnya Edge/Chrome/Brave terpasang
(Edge bawaan Windows cukup). URL `http://` lokal seperti Kebon Duren
tetap tampil, berbeda dengan LIVE Studio resmi yang memblokirnya.

### Canvas interaktif & transform (v1.4.0)

Preview tengah adalah canvas: **klik** source untuk memilih, **seret**
untuk pindah (snap ke tengah/tepi), **seret sudut kanan-bawah** untuk
resize, panah keyboard geser 1% (Shift = 5%). Di panel kanan ada
transform lengkap: posisi/ukuran %, kunci rasio, mode isi kotak
**Fill/Fit/Stretch**, **crop** tiap sisi sumber, dan **opacity**.
Source **Area Layar** menangkap rect piksel pilihan di desktop saja.

Preview scene di tengah memperbarui diri tiap ±1,5 detik saat tidak live,
dan mati otomatis saat live supaya tidak makan CPU. Bisa dimatikan lewat
checkbox **Preview scene**.

### 5. Atur kualitas (panel kanan)

- **Judul live**: judul yang tampil ke penonton.
- **Resolusi**: `720×1280 portrait` paling seimbang buat laptop kentang;
  `540×960 hemat` kalau CPU masih berat; landscape untuk live game PC.
- **FPS**: 30 cukup; 60 hanya kalau laptop kuat.
- **Bitrate**: 2500 kbps standar; 1500 kbps untuk internet pelan.
- **Encoder**: **QuickSync** (GPU Intel) paling ringan; kalau gagal,
  aplikasi otomatis fallback ke libx264.
- **Audio mixer**: centang 🎤 Microphone dan/atau 🔊 Suara desktop,
  pilih device, atur volume per channel; keduanya dicampur. Suara
  desktop butuh device loopback (Stereo Mix / virtual-audio-capturer).
  Keduanya mati = silent.

Klik **💾 Simpan config** supaya pengaturan tersimpan di `kebon-live.txt`
di sebelah exe (nama file lama dipertahankan demi kompatibilitas).

### 6. GO LIVE

1. Pastikan akun, source, dan judul sudah benar; cek preview scene.
2. Klik **▶ GO LIVE** merah di kanan atas.
3. Aplikasi membuat room, mulai push RTMP, dan header menampilkan
   `● LIVE 00:00:00` plus penonton/like.
4. Klik **■ Akhiri Live** untuk berhenti; room ditutup otomatis.

Jangan buka TikTok LIVE Studio resmi bersamaan saat live dengan aplikasi
ini, dan tutup browser berat (Brave/Chrome banyak tab) kalau CPU penuh.

## Troubleshooting

| Gejala | Penyebab & solusi |
| --- | --- |
| Preview kosong / gagal terus | Lihat panel **FFMPEG** + log: path ffmpeg yang dipakai dan error persisnya tampil di sana. Isi path manual atau klik **Unduh ffmpeg Otomatis**. Window yang dipilih juga harus sedang dibuka. |
| `jendela dengan judul itu tidak ketemu` | Judul window berubah. Klik **↻ Muat**, pilih window dari dropdown, atau pakai source Seluruh desktop. |
| `server TikTok menolak publish RTMP` | Kandidat push URL ditolak; aplikasi mencoba kandidat berikutnya otomatis. Kalau semua gagal, login QR ulang lalu GO LIVE lagi. |
| `encoder QuickSync gagal` | Driver/GPU tidak mendukung; aplikasi fallback libx264. Turunkan resolusi ke 540×960. |
| Login QR `session expired` | Hapus file sesi akun di `accounts/`, login QR ulang. |
| QR tidak muncul / endpoint gagal | Cek internet; coba lagi, aplikasi mencoba beberapa host. |
| Live gelap di HP penonton | Naikkan brightness scene/source, pastikan encoder QuickSync, cek preview sebelum live. |
| CPU 100% / lag | Resolusi 540×960, FPS 24–30, bitrate 1500k, tutup browser dan Studio resmi, matikan preview. |
| SmartScreen memblokir | **More info → Run anyway**. Exe belum code-signed. |

Log di bagian bawah aplikasi selalu menyebut penyebab kegagalan dalam
bahasa Indonesia — baca baris terakhirnya dulu.

## Cara kerja (singkat)

Login QR passport, cookie sesi disinkron antar domain TikTok,
`create_info` + `createRoom` untuk membuat room dan mengambil push URL,
lalu ffmpeg menangkap layar (gdigrab), encode QuickSync/libx264 format
FLV ketat TikTok (profile main, keyframe 2 detik, AAC), dan push RTMP.
Ping anchor berkala menjaga room tetap hidup; statistik penonton/like
diambil dari room info.

## Batas jujur

- Feed **chat/gift penuh belum ada**; yang tampil statistik penonton/like.
  Untuk live interaktif, chat/gift dibaca aplikasi pendampingmu sendiri.
- Suara desktop butuh device loopback; tanpa itu pilih mic/silent.
- Protokol login/room adalah protokol tertutup TikTok yang bisa berubah
  kapan saja; aplikasi bisa berhenti bekerja setelah update TikTok.
- Risiko pembatasan akun ada karena ini bukan klien resmi.

## Build sendiri

```
cargo build --release
```

Hasilnya `target/release/tiktok-studio-lite.exe`. Rilis resmi dibangun
otomatis oleh GitHub Actions setiap tag `v*`.

## Auto-update (v1.4.0)

Saat dibuka aplikasi mengecek GitHub Releases. Kalau ada versi baru,
tombol hijau **Update ke x.y.z** muncul di atas: klik, exe baru diunduh,
mengganti exe lama, dan aplikasi restart sendiri — tidak perlu download
manual lagi. Cek manual ada di panel kanan bagian **TENTANG**. Update
ditunda otomatis kalau sedang live.

## Kredit

Dibuat oleh **Moga** ([@mochmaulana347](https://github.com/mochmaulana347)) · Telegram **@wolfzix** · TikTok **@schvir**.
Terima kasih sudah mencoba — laporan bug dan hasil tes di laptopmu sangat
membantu.
