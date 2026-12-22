//! Backend monitoring debit air LoRaWAN.
//!
//! Alur: ChirpStack (MQTT integration, JSON) -> Mosquitto -> backend ini
//!       -> PostgreSQL/TimescaleDB -> API JSON + dashboard statis.
//!
//! Payload uplink yang diharapkan dari codec device profile ChirpStack:
//!   { "object": { "flow_m3h": 12.4, "total_m3": 1284732.0 }, ... }
//! Alias yang juga diterima: flow/flow_rate/debit, total/totalizer/volume.

use anyhow::{Context, Result};
use axum::{extract::{Query, State}, response::{Html, Json}, routing::get, Router};
use chrono::{DateTime, Utc};
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use std::collections::HashMap;
use std::time::Duration;

const DASHBOARD: &str = include_str!("../static/index.html");

#[derive(Clone)]
struct AppState {
    db: PgPool,
}

#[derive(Debug, Clone, PartialEq)]
struct Uplink {
    dev_eui: String,
    device_name: String,
    flow_m3h: Option<f64>,
    total_m3: Option<f64>,
    rssi: Option<i32>,
    snr: Option<f64>,
    sf: Option<i32>,
}

/// Ambil angka dari object payload dengan beberapa alias nama field.
fn pick(obj: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| obj.get(*k).and_then(Value::as_f64))
}

/// Parse event uplink ChirpStack v4 (MQTT integration, json=true).
fn parse_uplink(payload: &[u8]) -> Option<Uplink> {
    let v: Value = serde_json::from_slice(payload).ok()?;
    let info = v.get("deviceInfo")?;
    let dev_eui = info.get("devEui")?.as_str()?.to_lowercase();
    let device_name = info
        .get("deviceName")
        .and_then(Value::as_str)
        .unwrap_or(&dev_eui)
        .to_string();
    let obj = v.get("object").cloned().unwrap_or(Value::Null);
    let rx = v
        .get("rxInfo")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    // AS923: DR0=SF12 ... DR5=SF7
    let sf = v.get("dr").and_then(Value::as_i64).map(|dr| (12 - dr) as i32);
    Some(Uplink {
        dev_eui,
        device_name,
        flow_m3h: pick(&obj, &["flow_m3h", "flow", "flow_rate", "debit"]),
        total_m3: pick(&obj, &["total_m3", "total", "totalizer", "volume"]),
        rssi: rx.get("rssi").and_then(Value::as_i64).map(|x| x as i32),
        snr: rx.get("snr").and_then(Value::as_f64),
        sf,
    })
}

async fn init_db(db: &PgPool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS points (
            dev_eui TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            location TEXT NOT NULL DEFAULT '',
            created_at TIMESTAMPTZ NOT NULL DEFAULT now()
        )",
    )
    .execute(db)
    .await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS readings (
            time TIMESTAMPTZ NOT NULL DEFAULT now(),
            dev_eui TEXT NOT NULL REFERENCES points(dev_eui),
            flow_m3h DOUBLE PRECISION,
            total_m3 DOUBLE PRECISION,
            rssi INTEGER,
            snr DOUBLE PRECISION,
            sf INTEGER
        )",
    )
    .execute(db)
    .await?;
    // TimescaleDB bila tersedia; abaikan bila extension tidak ada.
    let _ = sqlx::query("CREATE EXTENSION IF NOT EXISTS timescaledb").execute(db).await;
    let _ = sqlx::query(
        "SELECT create_hypertable('readings', 'time', if_not_exists => TRUE)",
    )
    .execute(db)
    .await;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS readings_dev_time_idx ON readings (dev_eui, time DESC)",
    )
    .execute(db)
    .await?;
    Ok(())
}

async fn store(db: &PgPool, up: &Uplink) -> Result<()> {
    sqlx::query(
        "INSERT INTO points (dev_eui, name) VALUES ($1, $2)
         ON CONFLICT (dev_eui) DO UPDATE SET name = EXCLUDED.name",
    )
    .bind(&up.dev_eui)
    .bind(&up.device_name)
    .execute(db)
    .await?;
    sqlx::query(
        "INSERT INTO readings (dev_eui, flow_m3h, total_m3, rssi, snr, sf)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(&up.dev_eui)
    .bind(up.flow_m3h)
    .bind(up.total_m3)
    .bind(up.rssi)
    .bind(up.snr)
    .bind(up.sf)
    .execute(db)
    .await?;
    Ok(())
}

async fn mqtt_loop(db: PgPool) {
    let host = std::env::var("MQTT_HOST").unwrap_or_else(|_| "mosquitto".into());
    let port: u16 = std::env::var("MQTT_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1883);
    loop {
        let mut opts = MqttOptions::new("debit-air-backend", &host, port);
        opts.set_keep_alive(Duration::from_secs(30));
        let (client, mut eventloop) = AsyncClient::new(opts, 100);
        if let Err(e) = client
            .subscribe("application/+/device/+/event/up", QoS::AtLeastOnce)
            .await
        {
            eprintln!("mqtt subscribe gagal: {e}");
        }
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    if let Some(up) = parse_uplink(&p.payload) {
                        if let Err(e) = store(&db, &up).await {
                            eprintln!("simpan uplink {} gagal: {e:#}", up.dev_eui);
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    eprintln!("mqtt terputus: {e}, reconnect 5 detik");
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

#[derive(Serialize)]
struct PointOut {
    dev_eui: String,
    name: String,
    location: String,
    flow_m3h: Option<f64>,
    total_m3: Option<f64>,
    today_m3: Option<f64>,
    rssi: Option<i32>,
    snr: Option<f64>,
    sf: Option<i32>,
    last_seen: Option<DateTime<Utc>>,
    online: bool,
}

async fn api_points(State(st): State<AppState>) -> Json<Vec<PointOut>> {
    let rows = sqlx::query_as::<_, (String, String, String, Option<f64>, Option<f64>,
        Option<f64>, Option<i32>, Option<f64>, Option<i32>, Option<DateTime<Utc>>)>(
        "SELECT p.dev_eui, p.name, p.location, r.flow_m3h, r.total_m3,
                (SELECT MAX(total_m3) - MIN(total_m3) FROM readings
                  WHERE dev_eui = p.dev_eui
                    AND time >= date_trunc('day', now() AT TIME ZONE 'Asia/Jakarta')
                                 AT TIME ZONE 'Asia/Jakarta') AS today_m3,
                r.rssi, r.snr, r.sf, r.time
           FROM points p
           LEFT JOIN LATERAL (
                SELECT * FROM readings WHERE dev_eui = p.dev_eui
                ORDER BY time DESC LIMIT 1) r ON TRUE
          ORDER BY p.location, p.name",
    )
    .fetch_all(&st.db)
    .await
    .unwrap_or_default();
    let now = Utc::now();
    Json(
        rows.into_iter()
            .map(|r| PointOut {
                online: r.9.map(|t| (now - t).num_minutes() <= 15).unwrap_or(false),
                dev_eui: r.0,
                name: r.1,
                location: r.2,
                flow_m3h: r.3,
                total_m3: r.4,
                today_m3: r.5,
                rssi: r.6,
                snr: r.7,
                sf: r.8,
                last_seen: r.9,
            })
            .collect(),
    )
}

#[derive(Deserialize)]
struct SeriesQuery {
    dev_eui: String,
    hours: Option<i64>,
}

#[derive(Serialize)]
struct SeriesPoint {
    time: DateTime<Utc>,
    flow_m3h: Option<f64>,
    total_m3: Option<f64>,
}

async fn api_series(
    State(st): State<AppState>,
    Query(q): Query<SeriesQuery>,
) -> Json<Vec<SeriesPoint>> {
    let hours = q.hours.unwrap_or(24).clamp(1, 24 * 31);
    let rows = sqlx::query_as::<_, (DateTime<Utc>, Option<f64>, Option<f64>)>(
        "SELECT time, flow_m3h, total_m3 FROM readings
          WHERE dev_eui = $1 AND time >= now() - ($2 || ' hours')::interval
          ORDER BY time",
    )
    .bind(q.dev_eui.to_lowercase())
    .bind(hours.to_string())
    .fetch_all(&st.db)
    .await
    .unwrap_or_default();
    Json(
        rows.into_iter()
            .map(|r| SeriesPoint { time: r.0, flow_m3h: r.1, total_m3: r.2 })
            .collect(),
    )
}

async fn api_summary(State(st): State<AppState>) -> Json<HashMap<String, Value>> {
    let row = sqlx::query_as::<_, (i64, i64, Option<f64>)>(
        "SELECT (SELECT COUNT(*) FROM points),
                (SELECT COUNT(DISTINCT dev_eui) FROM readings
                  WHERE time >= now() - interval '15 minutes'),
                (SELECT SUM(flow_m3h) FROM (
                    SELECT DISTINCT ON (dev_eui) flow_m3h, time FROM readings
                    ORDER BY dev_eui, time DESC) latest
                  WHERE time >= now() - interval '15 minutes')",
    )
    .fetch_one(&st.db)
    .await
    .unwrap_or((0, 0, None));
    let mut m = HashMap::new();
    m.insert("points_total".into(), Value::from(row.0));
    m.insert("points_online".into(), Value::from(row.1));
    m.insert(
        "total_flow_m3h".into(),
        row.2.map(Value::from).unwrap_or(Value::Null),
    );
    Json(m)
}

#[tokio::main]
async fn main() -> Result<()> {
    let database_url =
        std::env::var("DATABASE_URL").context("DATABASE_URL belum diset")?;
    let bind = std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8081".into());

    let db = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .context("gagal konek PostgreSQL")?;
    init_db(&db).await.context("gagal inisialisasi skema")?;

    tokio::spawn(mqtt_loop(db.clone()));

    let app = Router::new()
        .route("/", get(|| async { Html(DASHBOARD) }))
        .route("/api/health", get(|| async { Json(serde_json::json!({"ok": true})) }))
        .route("/api/points", get(api_points))
        .route("/api/series", get(api_series))
        .route("/api/summary", get(api_summary))
        .with_state(AppState { db });

    let listener = tokio::net::TcpListener::bind(&bind).await?;
    println!("debit-air-backend listen di {bind}");
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_uplink_chirpstack() {
        let payload = br#"{
            "deviceInfo": {"devEui": "A840410001234567", "deviceName": "A-01 Inlet utama"},
            "dr": 5,
            "object": {"flow_m3h": 52.4, "total_m3": 1284732.0},
            "rxInfo": [{"rssi": -84, "snr": 9.5}]
        }"#;
        let up = parse_uplink(payload).expect("payload valid");
        assert_eq!(up.dev_eui, "a840410001234567");
        assert_eq!(up.flow_m3h, Some(52.4));
        assert_eq!(up.total_m3, Some(1284732.0));
        assert_eq!(up.rssi, Some(-84));
        assert_eq!(up.sf, Some(7));
    }

    #[test]
    fn parse_uplink_alias_dan_tanpa_object() {
        let payload = br#"{"deviceInfo":{"devEui":"0011223344556677"},
                           "object":{"debit":3.5,"totalizer":99.0}}"#;
        let up = parse_uplink(payload).expect("payload valid");
        assert_eq!(up.flow_m3h, Some(3.5));
        assert_eq!(up.total_m3, Some(99.0));
        assert!(parse_uplink(b"{}").is_none());
    }
}
