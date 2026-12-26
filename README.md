# Ruztpi Berbagi (`rshare`)

Berbagi satu folder dengan ponsel dan PC di jaringan rumah, untuk Raspberry Pi 1 (ARMv6, Alpine).
Kedua cara berbagi **mati** sampai dinyalakan.

| | Lewat browser | Folder jaringan Windows (Samba) |
|---|---|---|
| Di perangkat lain | Buka `http://IP-Pi:8080` atau pindai kode QR, ketik PIN | Ketik `\\IP-Pi\Berbagi` di Explorer |
| Masuk dengan | PIN 6 angka, baru setiap kali dinyalakan | Pengguna Pi dan kata sandi berbagi tersendiri |
| Mati | Saat jendela ditutup | Saat dimatikan atau Pi dimulai ulang |
| Perlu | Tidak ada tambahan | Paket Samba, dipasang otomatis saat pertama dinyalakan (perlu internet) |

Folder bawaan: `~/Berbagi`. Bisa diganti ke folder lain di dalam folder rumah, atau di flashdisk.

## Keamanan

- Halaman web memakai HTTP tanpa penyandian: pakailah hanya di jaringan yang Anda percaya.
- Hanya alamat jaringan lokal yang dilayani.
- Lima PIN salah mengunci selama 30 detik, lalu makin lama.
- Lewat browser, berkas bisa diunduh dan ditambahkan, tidak bisa ditimpa atau dihapus.
  Berkas tersembunyi dan pintasan yang menunjuk ke luar folder tidak bisa dibuka.
- Lewat Samba, pemegang kata sandi bisa membaca, menulis, dan **menghapus** isi folder.
- Hanya `rshare --helper on FOLDER|off` yang berjalan sebagai root.

## Membangun

```sh
cargo test
sh armv6/build-armv6-musl.sh   # perlu: rustup target add arm-unknown-linux-musleabihf
```

Kebutuhan saat berjalan: `font-dejavu`, `sudo` atau `sudo-rs`; `rfm` untuk "Buka folder".
