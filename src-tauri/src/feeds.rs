//! 药丸在线信息源:一言与和风天气。
//!
//! 请求放在 Rust 侧而不是 WebView fetch:不受 CORS/CSP 域名白名单限制,
//! API Key 不暴露给渲染层,超时与城市 ID 缓存也集中在一处。

use crate::db::App;
use serde::Deserialize;
use tauri::State;

const DEFAULT_WEATHER_HOST: &str = "devapi.qweather.com";

#[derive(Deserialize)]
struct GeoResponse {
  code: Option<String>,
  location: Option<Vec<GeoLocation>>,
}

#[derive(Deserialize)]
struct GeoLocation {
  id: String,
}

#[derive(Deserialize)]
struct WeatherResponse {
  code: Option<String>,
  now: Option<WeatherNow>,
}

#[derive(Deserialize)]
struct WeatherNow {
  temp: Option<String>,
  text: Option<String>,
}

/// 允许用户填控制台分配的专属 Host(如 xxx.re.qweatherapi.com),
/// 去掉 scheme/末尾斜杠后只接受合法的域名字符。
fn normalize_weather_host(raw: &str) -> Result<String, String> {
  let trimmed = raw.trim();
  let without_scheme = trimmed
    .strip_prefix("https://")
    .or_else(|| trimmed.strip_prefix("http://"))
    .unwrap_or(trimmed);
  let host = without_scheme.trim_end_matches('/').to_ascii_lowercase();
  if host.is_empty() {
    return Ok(DEFAULT_WEATHER_HOST.to_string());
  }
  if host.len() > 253
    || host.starts_with('.')
    || host.ends_with('.')
    || host.contains("..")
    || !host
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
  {
    return Err(format!("天气 API Host 不合法: {raw}"));
  }
  Ok(host)
}

fn weather_text(temp: &str, text: &str) -> Option<String> {
  let temp = temp.trim();
  let text = text.trim();
  if temp.is_empty() || text.is_empty() {
    return None;
  }
  Some(format!("{temp}° {text}"))
}

#[tauri::command]
pub async fn fetch_quote(state: State<'_, App>, categories: String) -> Result<String, String> {
  let mut url =
    reqwest::Url::parse("https://v1.hitokoto.cn/").map_err(|e| format!("一言地址无效: {e}"))?;
  {
    let mut query = url.query_pairs_mut();
    query.append_pair("max_length", "18");
    for category in categories
      .split(',')
      .map(str::trim)
      .filter(|c| !c.is_empty())
    {
      // hitokoto 支持重复 c 参数,和前端原实现保持一致
      query.append_pair("c", category);
    }
  }
  let response = state
    .http
    .get(url)
    .send()
    .await
    .map_err(|e| format!("一言请求失败: {e}"))?;
  if !response.status().is_success() {
    return Err(format!("一言请求失败: HTTP {}", response.status()));
  }
  let body: serde_json::Value = response
    .json()
    .await
    .map_err(|e| format!("一言响应解析失败: {e}"))?;
  body
    .get("hitokoto")
    .and_then(|value| value.as_str())
    .map(str::trim)
    .filter(|text| !text.is_empty())
    .map(ToOwned::to_owned)
    .ok_or_else(|| "一言返回为空".into())
}

#[tauri::command]
pub async fn fetch_weather(
  state: State<'_, App>,
  api_key: String,
  api_host: String,
  city: String,
) -> Result<String, String> {
  let key = api_key.trim();
  let city = city.trim();
  if key.is_empty() || city.is_empty() {
    return Err("未配置天气 Key 或城市".into());
  }
  let host = normalize_weather_host(&api_host)?;
  let cache_key = format!("{host}|{city}|{key}");

  let cached = state
    .weather_city_cache
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner())
    .get(&cache_key)
    .cloned();

  let location_id = if let Some(id) = cached {
    id
  } else {
    let url = format!("https://{host}/geo/v2/city/lookup");
    let response = state
      .http
      .get(&url)
      .query(&[("location", city), ("key", key)])
      .send()
      .await
      .map_err(|e| format!("城市解析失败: {e}"))?;
    if !response.status().is_success() {
      return Err(format!("城市解析失败: HTTP {}", response.status()));
    }
    let body: GeoResponse = response
      .json()
      .await
      .map_err(|e| format!("城市解析响应失败: {e}"))?;
    if body.code.as_deref() != Some("200") {
      return Err(format!(
        "城市解析失败: code={}",
        body.code.unwrap_or_default()
      ));
    }
    let id = body
      .location
      .and_then(|mut list| {
        if list.is_empty() {
          None
        } else {
          Some(list.remove(0).id)
        }
      })
      .filter(|id| !id.is_empty())
      .ok_or_else(|| format!("找不到城市: {city}"))?;
    let mut cache = state
      .weather_city_cache
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.len() > 100 {
      cache.clear();
    }
    cache.insert(cache_key, id.clone());
    id
  };

  let url = format!("https://{host}/v7/weather/now");
  let response = state
    .http
    .get(&url)
    .query(&[("location", location_id.as_str()), ("key", key)])
    .send()
    .await
    .map_err(|e| format!("天气请求失败: {e}"))?;
  if !response.status().is_success() {
    return Err(format!("天气请求失败: HTTP {}", response.status()));
  }
  let body: WeatherResponse = response
    .json()
    .await
    .map_err(|e| format!("天气响应解析失败: {e}"))?;
  if body.code.as_deref() != Some("200") {
    return Err(format!(
      "天气接口失败: code={}",
      body.code.unwrap_or_default()
    ));
  }
  let now = body.now.ok_or_else(|| "天气返回为空".to_string())?;
  weather_text(
    now.temp.as_deref().unwrap_or(""),
    now.text.as_deref().unwrap_or(""),
  )
  .ok_or_else(|| "天气返回为空".into())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn normalizes_weather_host() {
    assert_eq!(
      normalize_weather_host("").unwrap(),
      DEFAULT_WEATHER_HOST.to_string()
    );
    assert_eq!(
      normalize_weather_host("https://abc.re.qweatherapi.com/").unwrap(),
      "abc.re.qweatherapi.com"
    );
    assert!(normalize_weather_host("bad host").is_err());
    assert!(normalize_weather_host("http://evil.com/path").is_err());
  }

  #[test]
  fn formats_weather_text() {
    assert_eq!(weather_text("21", "阴"), Some("21° 阴".to_string()));
    assert_eq!(weather_text("  ", "阴"), None);
    assert_eq!(weather_text("21", ""), None);
  }
}
