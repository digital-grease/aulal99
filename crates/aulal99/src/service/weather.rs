// SPDX-FileCopyrightText: 2026 digitalgrease
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Weather from Open-Meteo, which needs no account. It receives coordinates
//! rounded to one decimal, about 11 km.

use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::config::Weather;

/// The current weather, in the form the screen takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Now {
    pub temperature: u8,
    pub humidity: u8,
    pub condition: u8,
}

#[derive(Deserialize)]
struct Forecast {
    current: Current,
}

#[derive(Deserialize)]
struct Current {
    temperature_2m: f64,
    relative_humidity_2m: f64,
    weather_code: u8,
}

#[derive(Deserialize)]
struct Places {
    #[serde(default)]
    results: Vec<Place>,
}

#[derive(Deserialize)]
struct Place {
    name: String,
    latitude: f64,
    longitude: f64,
    admin1: Option<String>,
    country: Option<String>,
}

fn get<T: serde::de::DeserializeOwned>(url: &str, query: &[(&str, &str)]) -> Result<T> {
    let agent =
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).build().new_agent();
    let mut response =
        agent.get(url).query_pairs(query.iter().copied()).call().context("asking Open-Meteo")?;
    response.body_mut().read_json().context("reading Open-Meteo's answer")
}

/// The current weather.
pub fn now(place: &Weather) -> Result<Now> {
    let (latitude, longitude) = (format!("{:.1}", place.latitude), format!("{:.1}", place.longitude));
    let unit = if place.fahrenheit { "fahrenheit" } else { "celsius" };
    let forecast: Forecast = get(
        "https://api.open-meteo.com/v1/forecast",
        &[
            ("latitude", &latitude),
            ("longitude", &longitude),
            ("current", "temperature_2m,relative_humidity_2m,weather_code"),
            ("temperature_unit", unit),
        ],
    )?;
    Ok(convert(&forecast.current))
}

/// Finds a place by name.
pub fn find(name: &str, fahrenheit: bool) -> Result<Weather> {
    let places: Places =
        get("https://geocoding-api.open-meteo.com/v1/search", &[("name", name), ("count", "1")])?;
    let place = places.results.into_iter().next().with_context(|| format!("no place called {name:?}"))?;
    let parts = [Some(place.name), place.admin1, place.country];
    Ok(Weather {
        place: parts.into_iter().flatten().collect::<Vec<_>>().join(", "),
        latitude: rounded(place.latitude),
        longitude: rounded(place.longitude),
        fahrenheit,
    })
}

fn rounded(degrees: f64) -> f64 {
    (degrees * 10.0).round() / 10.0
}

fn convert(current: &Current) -> Now {
    Now {
        // The screen has two digits and no minus sign.
        temperature: whole(current.temperature_2m, 99.0),
        humidity: whole(current.relative_humidity_2m, 100.0),
        condition: condition(current.weather_code),
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..=100 first")]
fn whole(value: f64, max: f64) -> u8 {
    value.round().clamp(0.0, max) as u8
}

/// Reduces a WMO weather code to clear, partly cloudy, cloudy, rain, storm or
/// snow, numbered from 0.
const fn condition(code: u8) -> u8 {
    match code {
        0 | 1 => 0,
        2 => 1,
        71..=77 | 85 | 86 => 5,
        95..=99 => 4,
        51..=67 | 80..=82 => 3,
        _ => 2,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_becomes_what_the_screen_can_show() {
        let text = r#"{"latitude":40.0,"current":{"time":"x","temperature_2m":43.7,"relative_humidity_2m":30,"weather_code":61}}"#;
        let forecast: Forecast = serde_json::from_str(text).unwrap();
        assert_eq!(convert(&forecast.current), Now { temperature: 44, humidity: 30, condition: 3 });
        let extreme = |t| convert(&Current { temperature_2m: t, relative_humidity_2m: 0.0, weather_code: 0 });
        assert_eq!((extreme(-12.0).temperature, extreme(104.0).temperature), (0, 99));
    }

    #[test]
    fn coordinates_are_rounded() {
        assert!((rounded(37.21533) - 37.2).abs() < 1e-9);
        assert!((rounded(-93.29824) + 93.3).abs() < 1e-9);
    }
}
