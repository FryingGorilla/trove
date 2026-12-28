//! The weather where you say you are, from Open-Meteo (no key, no account).
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::ai::download;
use crate::error::{Error, Result};
use crate::prefs::{Section, get_section};
use crate::store::Db;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// What you call it; empty leaves weather out.
    pub place: String,
    pub lat: f64,
    pub lon: f64,
}

impl Section for Settings {
    const KEY: &'static str = "weather";

    fn check(&mut self) -> std::result::Result<(), String> {
        if self.place.len() > 80 || !(-90.0..=90.0).contains(&self.lat) {
            return Err("not a place".into());
        }
        if !(-180.0..=180.0).contains(&self.lon) {
            return Err("not a place".into());
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct Weather {
    /// The last answer, for which place, and when.
    last: Arc<Mutex<Option<(String, Instant, Value)>>>,
}

/// The parts of Open-Meteo's answer that are shown.
fn compact(body: &Value) -> Value {
    let now = &body["current"];
    let hourly = &body["hourly"];
    let daily = &body["daily"];
    let current = now["time"].as_str().unwrap_or_default();
    // Times are local, written so that they sort as text.
    let hours: Vec<Value> = hourly["time"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, t)| t.as_str().is_some_and(|t| t > current))
        .take(24)
        .map(|(i, t)| {
            json!({ "time": t, "temp": hourly["temperature_2m"][i],
                "code": hourly["weather_code"][i],
                "chance": hourly["precipitation_probability"][i] })
        })
        .collect();
    let days: Vec<Value> = daily["time"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, day)| {
            json!({ "day": day, "max": daily["temperature_2m_max"][i],
                "min": daily["temperature_2m_min"][i], "code": daily["weather_code"][i],
                "rain": daily["precipitation_sum"][i],
                "chance": daily["precipitation_probability_max"][i],
                "sunrise": daily["sunrise"][i], "sunset": daily["sunset"][i] })
        })
        .collect();
    json!({ "temp": now["temperature_2m"], "feels": now["apparent_temperature"],
        "code": now["weather_code"], "wind": now["wind_speed_10m"], "day": now["is_day"],
        "hours": hours, "days": days })
}

impl Weather {
    /// The forecast, asked at most every half hour.
    pub async fn now(&self, db: &Db) -> std::result::Result<Option<Value>, String> {
        let place: Settings = get_section(&db.lock());
        if place.place.is_empty() {
            return Ok(None);
        }
        let key = format!("{:.3},{:.3},{}", place.lat, place.lon, place.place);
        let mut last = self.last.lock().await;
        if let Some((for_key, at, value)) = last.as_ref()
            && *for_key == key
            && at.elapsed() < Duration::from_secs(1800)
        {
            return Ok(Some(value.clone()));
        }
        let url = format!(
            "https://api.open-meteo.com/v1/forecast?latitude={:.3}&longitude={:.3}\
             &current=temperature_2m,apparent_temperature,weather_code,wind_speed_10m,is_day\
             &hourly=temperature_2m,weather_code,precipitation_probability\
             &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum,\
             precipitation_probability_max,sunrise,sunset\
             &wind_speed_unit=ms&timezone=auto&forecast_days=5",
            place.lat, place.lon
        );
        let (status, body) = download(&url, 200_000).await?;
        if !status.is_success() {
            return Err(format!("the weather service said {status}"));
        }
        let body: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        let mut value = compact(&body);
        value["place"] = place.place.into();
        *last = Some((key, Instant::now(), value.clone()));
        Ok(Some(value))
    }
}

#[derive(Deserialize)]
struct Named {
    q: String,
}

/// Places of that name, to pick from.
async fn places(Query(named): Query<Named>) -> Result<Json<Vec<Value>>> {
    let name: String = named
        .q
        .chars()
        .take(60)
        .map(|c| match c {
            c if c.is_alphanumeric() || c == '-' => c.to_string(),
            _ => "+".into(),
        })
        .collect();
    let url = reqwest::Url::parse(&format!(
        "https://geocoding-api.open-meteo.com/v1/search?count=8&language=en&name={name}"
    ))
    .map_err(|e| Error::Internal(e.to_string()))?;
    let (_, body) = download(url.as_str(), 100_000).await.map_err(Error::Bad)?;
    let body: Value = serde_json::from_str(&body).unwrap_or_default();
    Ok(Json(
        body["results"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| {
                json!({ "place": r["name"], "region": r["admin1"], "country": r["country"],
                    "lat": r["latitude"], "lon": r["longitude"] })
            })
            .collect(),
    ))
}

pub fn routes(weather: &Weather) -> Router<Db> {
    let weather = weather.clone();
    Router::new()
        .route(
            "/api/weather",
            get(move |State(db): State<Db>| {
                let weather = weather.clone();
                async move {
                    let found = weather.now(&db).await.map_err(Error::Bad)?;
                    Ok::<_, Error>(Json(found))
                }
            }),
        )
        .route("/api/weather/places", get(places))
}
