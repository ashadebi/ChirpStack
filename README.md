# Monitoring Debit Air LoRaWAN — 12 Titik (AS923-2)

Stack siap deploy untuk memantau debit dan total volume air pada 12 titik
pengukuran di beberapa lokasi pabrik yang berjarak beberapa kilometer.
Satu gateway LoRaWAN per cluster lokasi; jarak antar lokasi diselesaikan
pada backhaul (Ethernet/fiber, 4G + WireGuard, atau radio PtP 5 GHz),
bukan dengan repeater LoRa.

```text
Flow meter -> Node LoRaWAN (Milesight UC300, panel IP65)
  -> Gateway LoRaWAN (Milesight UG67, AS923-2 920-923 MHz, tiang 10-15 m)
  -> Backhaul: Ethernet/fiber | 4G + WireGuard | PtP 5 GHz
  -> Server Debian (Docker Compose):
       ChirpStack v4 -> Mosquitto (MQTT) -> Backend Rust
       -> PostgreSQL/TimescaleDB -> Dashboard + API
```

Node LoRaWAN **tidak** memiliki alamat IP dan tidak memakai DHCP/MQTT.
Yang memiliki IP hanya gateway dan server. Gateway diarahkan manual ke
server ChirpStack (Semtech UDP port 1700 atau Basics Station port 3001);
MQTT hanya berjalan internal di server.

## Isi repo

| Path | Fungsi |
|---|---|
| `docker-compose.yml` | Seluruh stack: ChirpStack, Gateway Bridge, Mosquitto, PostgreSQL/TimescaleDB, Redis, backend |
| `chirpstack/chirpstack.toml` | Konfigurasi ChirpStack, satu region `as923_2`, MQTT integration JSON |
| `chirpstack/region_as923_2.toml` | Parameter region AS923-2 Indonesia (921,4/921,6 MHz, RX2 921,4 MHz) |
| `chirpstack/gateway-bridge.toml` | Gateway Bridge: Semtech UDP 1700 + Basics Station 3001 ke MQTT prefix `as923_2` |
| `mosquitto/mosquitto.conf` | Broker MQTT internal (tidak diekspos ke internet) |
| `backend/` | Backend Rust (axum + rumqttc + sqlx): subscribe MQTT, simpan totalizer, API, dashboard |
| `backend/static/index.html` | Dashboard ringan satu file, tanpa library eksternal |
| `docs/codec-uc300.js` | Contoh codec device profile ChirpStack |
| `db/init.sql` | Membuat database aplikasi `debit_air` |

## Deploy di Debian

Syarat: Debian 12/13, Docker Engine + Docker Compose, RAM 4 GB, SSD 40 GB.

```bash
git clone https://github.com/ashadebi/ChirpStack.git
cd ChirpStack
cp .env.example .env
nano .env        # ganti POSTGRES_PASSWORD dan CHIRPSTACK_API_SECRET
docker compose up -d --build
docker compose ps
```

Setelah naik:

- Dashboard debit air: `http://<IP-server>:8081`
- UI ChirpStack: `http://<IP-server>:8080` — login awal `admin` / `admin`,
  **segera ganti password**. Batasi aksesnya dengan firewall/VPN;
  jangan buka port 8080/8081/1700 ke internet publik tanpa perlindungan.
- Gateway lokasi jauh yang memakai 4G sebaiknya masuk lewat WireGuard VPN,
  bukan membuka port UDP/TCP ke publik.

Timezone host dan container diset `Asia/Jakarta` (WIB).

## Konfigurasi gateway (Milesight UG67)

1. Set region/frequency plan **AS923-2** (920–923 MHz). Jangan EU868/US915.
2. Beri IP static atau DHCP reservation di LAN pabrik; daya via PoE.
3. Arahkan packet forwarder ke IP server Debian:
   - Semtech UDP: server `<IP-server>`, port up/down `1700`, atau
   - Basics Station: `ws://<IP-server>:3001` (produksi: `wss://` atau VPN).
4. Di UI ChirpStack: buat tenant, lalu daftarkan gateway dengan Gateway EUI
   dari label perangkat, region AS923-2.

## Konfigurasi node (Milesight UC300 / node LoRaWAN lain)

1. Set region **AS923-2**, aktivasi **OTAA**, interval kirim 5 menit.
2. Hubungkan flow meter sesuai keluarannya:
   - **Pulse** → input DI node, atur K-factor (liter per pulse).
   - **Modbus RS485** → A/B ke node, samakan baud rate/parity/alamat slave,
     baca register debit + totalizer.
   - **4–20 mA** → input analog node, atur skala 4 mA = 0,
     20 mA = debit maksimum. Utamakan pulse/Modbus bila tersedia karena
     4–20 mA tidak membawa totalizer.
3. Di ChirpStack: buat device profile (region AS923-2, codec lihat
   `docs/codec-uc300.js`), aplikasi, lalu daftarkan device dengan
   DevEUI + JoinEUI + AppKey. Kunci-kunci ini jangan disebar.
4. Payload hasil codec yang diharapkan backend:

   ```json
   { "flow_m3h": 52.4, "total_m3": 1284732.0 }
   ```

   Alias `flow`/`debit` dan `total`/`totalizer`/`volume` juga diterima.

## API backend

| Endpoint | Keterangan |
|---|---|
| `GET /` | Dashboard |
| `GET /api/health` | `{"ok": true}` |
| `GET /api/points` | Titik terdaftar: debit terakhir, totalizer, volume hari ini (WIB), RSSI/SNR/SF, status online (≤15 menit) |
| `GET /api/series?dev_eui=<eui>&hours=24` | Deret waktu debit + totalizer satu titik |
| `GET /api/summary` | Jumlah titik, titik online, total debit semua titik |

Volume harian dihitung dari selisih totalizer maksimum–minimum hari itu,
sehingga paket radio yang hilang tidak menghilangkan volume.

## Keamanan

- Ganti semua password/secret di `.env`; file `.env` tidak di-commit.
- Port PostgreSQL dan MQTT tidak di-publish ke host.
- UI ChirpStack dan dashboard hanya untuk LAN/VPN; untuk akses jauh
  gunakan WireGuard, bukan membuka port ke internet.
- Backup volume `postgres-data` berkala (mis. `pg_dump` terjadwal).

## Pengembangan backend

```bash
cd backend
cargo test
DATABASE_URL=postgres://chirpstack:password@localhost/debit_air \
MQTT_HOST=localhost cargo run
```
