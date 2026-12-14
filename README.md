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
