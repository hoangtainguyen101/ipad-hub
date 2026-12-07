use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path as StdPath, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex as StdMutex},
};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    sync::Mutex,
    time::{sleep, Duration, Instant},
};

const THUMB_CACHE_MAX: usize = 64;
const STREAM_CACHE_MAX: usize = 16;
const STREAM_CACHE_TTL: Duration = Duration::from_secs(600);
const HLS_READY_TIMEOUT: Duration = Duration::from_secs(30);
const HLS_POLL_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Clone)]
struct CachedStream {
    title: String,
    vcodec: String,
    acodec: String,
    duration_secs: Option<u64>,
    urls: Vec<String>,
    cached_at: Instant,
}

pub struct YoutubeService {
    yt_dlp: Option<PathBuf>,
    ffmpeg: Option<PathBuf>,
    cookies_state: StdMutex<Option<(PathBuf, &'static str, usize)>>,
    http: reqwest::Client,
    thumb_cache: StdMutex<HashMap<String, Vec<u8>>>,
    stream_cache: StdMutex<HashMap<String, CachedStream>>,
    prepare_lock: Mutex<()>,
    active_ffmpeg: Mutex<Option<Child>>,
}

#[derive(Deserialize)]
struct CookiesSaveRequest {
    text: String,
}

#[derive(Deserialize)]
struct SearchQuery {
    q: Option<String>,
    sort: Option<String>,
    dur: Option<String>,
    when: Option<String>,
    token: Option<String>,
}

#[derive(Deserialize)]
struct PrepareQuery {
    quality: Option<String>,
    start: Option<u64>,
}

#[derive(Serialize)]
struct SearchItem {
    id: String,
    title: String,
    channel: String,
    duration: String,
    duration_secs: Option<u64>,
    views: String,
    published: String,
    thumb: String,
}

#[derive(Serialize)]
struct SearchResponse {
    items: Vec<SearchItem>,
    next_token: Option<String>,
}

#[derive(Serialize)]
struct SuggestResponse {
    suggestions: Vec<String>,
}

#[derive(Serialize)]
struct VideoInfoResponse {
    id: String,
    title: String,
    views: String,
    date: String,
    channel: String,
    subs: String,
    description: String,
    related: Vec<SearchItem>,
}

#[derive(Serialize)]
struct PrepareResponse {
    hls_url: String,
    title: String,
    mode: &'static str,
    duration_secs: Option<u64>,
    start: u64,
}

#[derive(Serialize, Debug, PartialEq)]
struct SponsorSegment {
    start: f64,
    end: f64,
    category: String,
}

#[derive(Serialize)]
struct SponsorsResponse {
    segments: Vec<SponsorSegment>,
}

impl YoutubeService {
    pub fn new() -> Self {
        let mut yt_dlp_fallbacks = Vec::new();
        let mut ffmpeg_fallbacks = Vec::new();

        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let local = PathBuf::from(&local_app);
            yt_dlp_fallbacks.push(local.join("Microsoft\\WinGet\\Links\\yt-dlp.exe"));
            ffmpeg_fallbacks.push(local.join("Microsoft\\WinGet\\Links\\ffmpeg.exe"));
            if let Ok(entries) = std::fs::read_dir(local.join("Programs\\Python")) {
                for entry in entries.flatten() {
                    yt_dlp_fallbacks.push(entry.path().join("Scripts\\yt-dlp.exe"));
                }
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let scoop = PathBuf::from(profile).join("scoop\\shims");
            yt_dlp_fallbacks.push(scoop.join("yt-dlp.exe"));
            ffmpeg_fallbacks.push(scoop.join("ffmpeg.exe"));
        }
        yt_dlp_fallbacks.push(PathBuf::from("C:\\ProgramData\\chocolatey\\bin\\yt-dlp.exe"));
        ffmpeg_fallbacks.push(PathBuf::from("C:\\ProgramData\\chocolatey\\bin\\ffmpeg.exe"));
        ffmpeg_fallbacks.push(PathBuf::from("C:\\ffmpeg\\bin\\ffmpeg.exe"));
        ffmpeg_fallbacks.push(PathBuf::from("C:\\Program Files\\ffmpeg\\bin\\ffmpeg.exe"));

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let env_raw = std::env::var("YT_COOKIES_B64")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| std::env::var("YT_COOKIES").ok().filter(|v| !v.trim().is_empty()));

        let cookies_state = match env_raw {
            None => {
                println!("[YT] No YT_COOKIES_B64 env var set");
                let _ = std::io::Write::flush(&mut std::io::stdout());
                None
            }
            Some(raw) => match parse_env_cookies_value(&raw) {
                Some((text, lines)) => {
                    let path = cookies_file_path();
                    match std::fs::write(&path, text.as_bytes()) {
                        Ok(()) => {
                            println!("[YT] Cookies loaded from env ({lines} lines)");
                            let _ = std::io::Write::flush(&mut std::io::stdout());
                            Some((path, "env", lines))
                        }
                        Err(e) => {
                            println!("[YT] Failed to write env cookies: {e}");
                            let _ = std::io::Write::flush(&mut std::io::stdout());
                            None
                        }
                    }
                }
                None => {
                    println!(
                        "[YT] YT_COOKIES_B64 set (len={}) but invalid/empty",
                        raw.trim().len()
                    );
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                    None
                }
            },
        };

        Self {
            yt_dlp: resolve_tool("YT_DLP_PATH", "yt-dlp", &yt_dlp_fallbacks),
            ffmpeg: resolve_tool("FFMPEG_PATH", "ffmpeg", &ffmpeg_fallbacks),
            cookies_state: StdMutex::new(cookies_state),
            http,
            thumb_cache: StdMutex::new(HashMap::new()),
            stream_cache: StdMutex::new(HashMap::new()),
            prepare_lock: Mutex::new(()),
            active_ffmpeg: Mutex::new(None),
        }
    }

    fn active_cookies_path(&self) -> Option<PathBuf> {
        self.cookies_state.lock().unwrap().as_ref().map(|(p, _, _)| p.clone())
    }

    pub fn is_yt_dlp_available(&self) -> bool {
        self.yt_dlp.is_some()
    }

    pub fn is_ffmpeg_available(&self) -> bool {
        self.ffmpeg.is_some()
    }

    pub async fn shutdown(&self) {
        self.kill_active_ffmpeg().await;
        let _ = tokio::fs::remove_dir_all(hls_root_dir()).await;
    }

    async fn kill_active_ffmpeg(&self) {
        let child_opt = self.active_ffmpeg.lock().await.take();
        if let Some(mut child) = child_opt {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }
}

pub fn router(service: Arc<YoutubeService>) -> Router {
    Router::new()
        .route("/api/yt/search", get(handle_search))
        .route("/api/yt/suggest", get(handle_suggest))
        .route("/api/yt/info/:id", get(handle_info))
        .route("/api/yt/thumb/:id", get(handle_thumb))
        .route("/api/yt/sponsors/:id", get(handle_sponsors))
        .route("/api/yt/prepare/:id", post(handle_prepare))
        .route("/api/yt/hls/:key/:file", get(handle_hls))
        .route("/api/yt/cookies/status", get(handle_cookies_status))
        .route("/api/yt/cookies", post(handle_cookies_save))
        .route("/api/yt/cookies/clear", post(handle_cookies_clear))
        .with_state(service)
}

fn json_error(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn resolve_tool(env_key: &str, name: &str, fallbacks: &[PathBuf]) -> Option<PathBuf> {
    if let Ok(custom) = std::env::var(env_key) {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
            if let Some(found) = find_on_path(trimmed) {
                return Some(found);
            }
        }
    }
    find_on_path(name)
        .or_else(|| fallbacks.iter().find(|p| p.is_file()).cloned())
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let exe_name = if cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(&exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
        let plain = dir.join(name);
        if plain.is_file() {
            return Some(plain);
        }
    }
    None
}

fn hls_root_dir() -> PathBuf {
    std::env::temp_dir().join("ipad-hub-hls")
}

fn cookies_file_path() -> PathBuf {
    std::env::temp_dir().join("ipad-hub-yt-cookies.txt")
}

pub fn validate_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn validate_hls_key(key: &str) -> bool {
    (1..=48).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn validate_hls_file(file: &str) -> bool {
    if file == "index.m3u8" {
        return true;
    }
    file.strip_prefix("seg_")
        .and_then(|s| s.strip_suffix(".ts"))
        .is_some_and(|digits| digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()))
}

fn take_id_token(s: &str) -> Option<String> {
    let end = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(s.len());
    let token = &s[..end];
    validate_video_id(token).then(|| token.to_string())
}

pub fn extract_video_id_from_url(input: &str) -> Option<String> {
    // ASCII lowercasing preserves byte offsets so slices into `input` stay valid.
    let lower = input.to_ascii_lowercase();
    for prefix in [
        "youtu.be/",
        "youtube.com/shorts/",
        "youtube.com/embed/",
        "youtube.com/live/",
    ] {
        if let Some(idx) = lower.find(prefix) {
            if let Some(id) = take_id_token(&input[idx + prefix.len()..]) {
                return Some(id);
            }
        }
    }
    if let Some(idx) = lower.find("youtube.com/watch") {
        let rest = &input[idx + "youtube.com/watch".len()..];
        let query_end = rest.find(|c: char| c.is_whitespace() || c == '#').unwrap_or(rest.len());
        for part in rest[..query_end].split(['?', '&']) {
            if let Some(val) = part.strip_prefix("v=").or_else(|| part.strip_prefix("V=")) {
                if let Some(id) = take_id_token(val) {
                    return Some(id);
                }
            }
        }
    }
    None
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let (mut buf, mut bits, mut padded) = (0u32, 0u8, false);
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            padded = true;
            continue;
        }
        if padded {
            return None;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn encode_base64(input: &[u8]) -> String {
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TBL[(b0 >> 2) as usize] as char);
        out.push(TBL[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TBL[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TBL[(b2 & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn validate_netscape_cookies(text: &str) -> Result<usize, &'static str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Nội dung cookies trống");
    }
    if trimmed.len() > 256 * 1024 {
        return Err("File cookies quá lớn (tối đa 256KB)");
    }
    let count = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && (!line.starts_with('#') || line.starts_with("#HttpOnly_"))
                && line.bytes().filter(|&b| b == b'\t').count() >= 6
        })
        .count();
    if count == 0 {
        return Err("Không thấy dòng cookies hợp lệ (cần định dạng Netscape cookies.txt)");
    }
    Ok(count)
}

fn parse_env_cookies_value(raw: &str) -> Option<(String, usize)> {
    let trimmed = raw.trim();
    let unquoted = if (trimmed.starts_with('"') && trimmed.ends_with('"'))
        || (trimmed.starts_with('\'') && trimmed.ends_with('\''))
    {
        trimmed[1..trimmed.len() - 1].trim()
    } else {
        trimmed
    };
    if unquoted.is_empty() {
        return None;
    }
    if let Ok(lines) = validate_netscape_cookies(unquoted) {
        return Some((format!("{unquoted}\n"), lines));
    }
    let bytes = decode_base64(unquoted)?;
    if bytes.is_empty() {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let lines = validate_netscape_cookies(&text).ok()?;
    Some((format!("{}\n", text.trim()), lines))
}

fn parse_duration_val(val: Option<&Value>) -> Option<u64> {
    let secs = val.and_then(Value::as_f64)?;
    (secs.is_finite() && secs >= 0.0).then(|| secs.round() as u64)
}

fn parse_duration_str(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("na") || s.eq_ignore_ascii_case("none") {
        return None;
    }
    if s.contains(':') {
        let parts: Vec<u64> = s
            .split(':')
            .map(|p| p.trim().parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()?;
        return match parts.as_slice() {
            [m, sec] if *sec < 60 => Some(m.saturating_mul(60).saturating_add(*sec)),
            [h, m, sec] if *m < 60 && *sec < 60 => Some(
                h.saturating_mul(3600)
                    .saturating_add(m.saturating_mul(60))
                    .saturating_add(*sec),
            ),
            _ => None,
        };
    }
    let secs: f64 = s.parse().ok()?;
    (secs.is_finite() && secs >= 0.0).then(|| secs.round() as u64)
}

fn format_duration(total: Option<u64>) -> String {
    let Some(total) = total else {
        return String::new();
    };
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn extract_balanced_json_object(s: &str) -> Option<&str> {
    let start = s.find('{')?;
    let bytes = s.as_bytes();
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[start..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

const YT_WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn build_search_sp(sort: Option<&str>, dur: Option<&str>, when: Option<&str>) -> Option<String> {
    let sort_code: Option<u8> = match sort.unwrap_or("relevance") {
        "date" => Some(2),
        "views" => Some(3),
        _ => None,
    };
    let when_code: Option<u8> = match when.unwrap_or("any") {
        "today" => Some(2),
        "week" => Some(3),
        "month" => Some(4),
        _ => None,
    };
    let dur_code: Option<u8> = match dur.unwrap_or("any") {
        "short" => Some(1),
        "long" => Some(2),
        "medium" => Some(3),
        _ => None,
    };
    if sort_code.is_none() && when_code.is_none() && dur_code.is_none() {
        return None;
    }
    let mut bytes = Vec::new();
    if let Some(sc) = sort_code {
        bytes.push(0x08);
        bytes.push(sc);
    }
    if when_code.is_some() || dur_code.is_some() {
        let mut sub = Vec::new();
        if let Some(wc) = when_code {
            sub.push(0x08);
            sub.push(wc);
        }
        sub.push(0x10);
        sub.push(0x01);
        if let Some(dc) = dur_code {
            sub.push(0x18);
            sub.push(dc);
        }
        bytes.push(0x12);
        bytes.push(sub.len() as u8);
        bytes.extend_from_slice(&sub);
    }
    Some(encode_base64(&bytes))
}

fn text_from_runs_or_simple(v: &Value) -> String {
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return s.trim().to_string();
    }
    if let Some(runs) = v.get("runs").and_then(Value::as_array) {
        let joined: String = runs
            .iter()
            .filter_map(|r| r.get("text").and_then(Value::as_str))
            .collect();
        return joined.trim().to_string();
    }
    String::new()
}

fn parse_video_renderer(vr: &Value) -> Option<SearchItem> {
    let id = vr.get("videoId").and_then(Value::as_str)?;
    if !validate_video_id(id) {
        return None;
    }
    let title = vr
        .get("title")
        .map(text_from_runs_or_simple)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Untitled".to_string());
    let channel = vr
        .get("ownerText")
        .or_else(|| vr.get("shortBylineText"))
        .or_else(|| vr.get("longBylineText"))
        .map(text_from_runs_or_simple)
        .unwrap_or_default();
    let duration = vr
        .get("lengthText")
        .map(text_from_runs_or_simple)
        .unwrap_or_default();
    let duration_secs = parse_duration_str(&duration);
    let views = vr
        .get("shortViewCountText")
        .or_else(|| vr.get("viewCountText"))
        .map(text_from_runs_or_simple)
        .unwrap_or_default();
    let published = vr
        .get("publishedTimeText")
        .map(text_from_runs_or_simple)
        .unwrap_or_default();
    Some(SearchItem {
        id: id.to_string(),
        title,
        channel,
        duration,
        duration_secs,
        views,
        published,
        thumb: format!("/api/yt/thumb/{id}"),
    })
}

fn extract_search_sections(sections: &[Value], max_items: usize) -> (Vec<SearchItem>, Option<String>) {
    let mut items = Vec::new();
    let mut next_token = None;
    for section in sections {
        if let Some(tok) = section
            .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
            .and_then(Value::as_str)
        {
            if next_token.is_none() && !tok.is_empty() {
                next_token = Some(tok.to_string());
            }
        }
        if let Some(contents) = section
            .pointer("/itemSectionRenderer/contents")
            .and_then(Value::as_array)
        {
            for entry in contents {
                if items.len() < max_items {
                    if let Some(item) = entry.get("videoRenderer").and_then(parse_video_renderer) {
                        items.push(item);
                    }
                }
            }
        }
    }
    (items, next_token)
}

fn parse_yt_initial_data_json(html: &str) -> Result<Value, String> {
    let marker = html
        .find("var ytInitialData = ")
        .map(|i| i + "var ytInitialData = ".len())
        .or_else(|| html.find("ytInitialData = ").map(|i| i + "ytInitialData = ".len()))
        .ok_or_else(|| "ytInitialData not found in YouTube HTML".to_string())?;
    let json_str = extract_balanced_json_object(&html[marker..])
        .ok_or_else(|| "Incomplete ytInitialData JSON".to_string())?;
    serde_json::from_str(json_str).map_err(|e| format!("Invalid ytInitialData JSON: {e}"))
}

fn extract_yt_initial_data_search(html: &str) -> Result<(Vec<SearchItem>, Option<String>), String> {
    let root = parse_yt_initial_data_json(html)?;
    let Some(sections) = root
        .pointer("/contents/twoColumnSearchResultsRenderer/primaryContents/sectionListRenderer/contents")
        .and_then(Value::as_array)
    else {
        return Ok((Vec::new(), None));
    };
    Ok(extract_search_sections(sections, 24))
}

fn extract_continuation_search(root: &Value) -> (Vec<SearchItem>, Option<String>) {
    let mut items = Vec::new();
    let mut next_token = None;
    let Some(cmds) = root
        .get("onResponseReceivedCommands")
        .and_then(Value::as_array)
    else {
        return (items, next_token);
    };
    for cmd in cmds {
        if let Some(cont_items) = cmd
            .pointer("/appendContinuationItemsAction/continuationItems")
            .and_then(Value::as_array)
        {
            let (mut batch, tok) = extract_search_sections(cont_items, 24usize.saturating_sub(items.len()));
            items.append(&mut batch);
            if next_token.is_none() {
                next_token = tok;
            }
        }
    }
    (items, next_token)
}

async fn search_youtube_web(
    http: &reqwest::Client,
    query: &str,
    sp: Option<&str>,
) -> Result<(Vec<SearchItem>, Option<String>), String> {
    let mut url = format!(
        "https://www.youtube.com/results?search_query={}&hl=vi&gl=VN",
        percent_encode(query)
    );
    if let Some(sp_val) = sp {
        url.push_str("&sp=");
        url.push_str(&percent_encode(sp_val));
    }
    let resp = http
        .get(&url)
        .header(header::USER_AGENT, YT_WEB_UA)
        .header(header::ACCEPT_LANGUAGE, "vi-VN,vi;q=0.9")
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("YouTube web search request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("YouTube web search HTTP {}", resp.status()));
    }
    let html = resp
        .text()
        .await
        .map_err(|e| format!("YouTube web search read failed: {e}"))?;
    extract_yt_initial_data_search(&html)
}

async fn search_youtube_continuation(
    http: &reqwest::Client,
    token: &str,
) -> Result<(Vec<SearchItem>, Option<String>), String> {
    let payload = json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20250101.00.00",
                "hl": "vi",
                "gl": "VN"
            }
        },
        "continuation": token
    });
    let resp = http
        .post("https://www.youtube.com/youtubei/v1/search?prettyPrint=false")
        .header(header::USER_AGENT, YT_WEB_UA)
        .header(header::ACCEPT_LANGUAGE, "vi-VN,vi;q=0.9")
        .header(header::CONTENT_TYPE, "application/json")
        .body(payload.to_string())
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("YouTube continuation request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("YouTube continuation HTTP {}", resp.status()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("YouTube continuation read failed: {e}"))?;
    let root: Value = serde_json::from_str(&body)
        .map_err(|e| format!("Invalid continuation JSON: {e}"))?;
    Ok(extract_continuation_search(&root))
}

fn parse_suggest_json(body: &str) -> Vec<String> {
    let Ok(Value::Array(root)) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(arr) = root.get(1).and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| v.as_str().map(str::trim))
        .filter(|s| !s.is_empty())
        .take(8)
        .map(str::to_string)
        .collect()
}

fn parse_lockup_item(lv: &Value) -> Option<SearchItem> {
    let id = lv.get("contentId").and_then(Value::as_str)?;
    if !validate_video_id(id) {
        return None;
    }
    let meta = lv.pointer("/metadata/lockupMetadataViewModel")?;
    let title = meta
        .pointer("/title/content")
        .and_then(Value::as_str)
        .unwrap_or("Untitled")
        .trim()
        .to_string();
    let rows = meta
        .pointer("/metadata/contentMetadataViewModel/metadataRows")
        .and_then(Value::as_array);
    let channel = rows
        .and_then(|r| r.first())
        .and_then(|r| r.pointer("/metadataParts/0/text/content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let row1_parts = rows
        .and_then(|r| r.get(1))
        .and_then(|r| r.get("metadataParts"))
        .and_then(Value::as_array);
    let views = row1_parts
        .and_then(|p| p.first())
        .and_then(|p| p.pointer("/text/content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let published = row1_parts
        .and_then(|p| p.get(1))
        .and_then(|p| p.pointer("/text/content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let duration = lv
        .pointer("/contentImage/thumbnailViewModel/overlays")
        .and_then(Value::as_array)
        .and_then(|overlays| {
            overlays.iter().find_map(|ov| {
                ov.pointer("/thumbnailOverlayBadgeViewModel/thumbnailBadges/0/thumbnailBadgeViewModel/text")
                    .and_then(Value::as_str)
            })
        })
        .unwrap_or("")
        .trim()
        .to_string();
    let duration_secs = parse_duration_str(&duration);
    Some(SearchItem {
        id: id.to_string(),
        title,
        channel,
        duration,
        duration_secs,
        views,
        published,
        thumb: format!("/api/yt/thumb/{id}"),
    })
}

fn extract_watch_info_and_related(html: &str, id: &str) -> Result<VideoInfoResponse, String> {
    let root = parse_yt_initial_data_json(html)?;
    let mut title = String::new();
    let mut views = String::new();
    let mut date = String::new();
    let mut channel = String::new();
    let mut subs = String::new();
    let mut description = String::new();

    if let Some(prim) = root
        .pointer("/contents/twoColumnWatchNextResults/results/results/contents")
        .and_then(Value::as_array)
    {
        for block in prim {
            if let Some(p1) = block.get("videoPrimaryInfoRenderer") {
                if let Some(t) = p1.get("title").map(text_from_runs_or_simple).filter(|s| !s.is_empty()) {
                    title = t;
                }
                if let Some(vc) = p1.pointer("/viewCount/videoViewCountRenderer") {
                    let v = vc
                        .get("viewCount")
                        .or_else(|| vc.get("shortViewCount"))
                        .map(text_from_runs_or_simple)
                        .unwrap_or_default();
                    if !v.is_empty() {
                        views = v;
                    }
                }
                if let Some(d) = p1.get("dateText").map(text_from_runs_or_simple).filter(|s| !s.is_empty()) {
                    date = d;
                }
            }
            if let Some(p2) = block.get("videoSecondaryInfoRenderer") {
                if let Some(owner) = p2.pointer("/owner/videoOwnerRenderer") {
                    let ch = owner
                        .get("title")
                        .map(text_from_runs_or_simple)
                        .unwrap_or_default();
                    if !ch.is_empty() {
                        channel = ch;
                    }
                    let sb = owner
                        .get("subscriberCountText")
                        .map(text_from_runs_or_simple)
                        .unwrap_or_default();
                    if !sb.is_empty() {
                        subs = sb;
                    }
                }
                let desc_raw = p2
                    .pointer("/attributedDescription/content")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        p2.get("description")
                            .map(text_from_runs_or_simple)
                            .unwrap_or_default()
                    });
                if !desc_raw.is_empty() {
                    description = desc_raw.chars().take(4000).collect();
                }
            }
        }
    }

    let mut related = Vec::new();
    if let Some(rel_list) = root
        .pointer("/contents/twoColumnWatchNextResults/secondaryResults/secondaryResults/results")
        .and_then(Value::as_array)
    {
        'rel: for entry in rel_list {
            if let Some(item) = entry
                .get("lockupViewModel")
                .and_then(parse_lockup_item)
                .or_else(|| entry.get("compactVideoRenderer").and_then(parse_video_renderer))
            {
                related.push(item);
                if related.len() >= 20 {
                    break 'rel;
                }
            }
            if let Some(inner) = entry
                .pointer("/itemSectionRenderer/contents")
                .and_then(Value::as_array)
            {
                for sub in inner {
                    if let Some(item) = sub
                        .get("lockupViewModel")
                        .and_then(parse_lockup_item)
                        .or_else(|| sub.get("compactVideoRenderer").and_then(parse_video_renderer))
                    {
                        related.push(item);
                        if related.len() >= 20 {
                            break 'rel;
                        }
                    }
                }
            }
        }
    }

    Ok(VideoInfoResponse {
        id: id.to_string(),
        title,
        views,
        date,
        channel,
        subs,
        description,
        related,
    })
}

fn yt_dlp_command(yt_dlp: &StdPath, cookies_path: Option<&StdPath>) -> Command {
    let mut cmd = Command::new(yt_dlp);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cookies) = cookies_path {
        cmd.arg("--cookies").arg(cookies);
    }
    cmd
}

async fn run_yt_dlp(mut cmd: Command, timeout_secs: u64) -> Result<std::process::Output, (StatusCode, String)> {
    let child = cmd
        .spawn()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("yt-dlp failed: {e}")))?;
    match tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait_with_output()).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err((StatusCode::INTERNAL_SERVER_ERROR, format!("yt-dlp failed: {e}"))),
        Err(_) => Err((StatusCode::GATEWAY_TIMEOUT, "yt-dlp timed out".to_string())),
    }
}

fn fallback_search_item(id: &str) -> SearchItem {
    SearchItem {
        id: id.to_string(),
        title: id.to_string(),
        channel: String::new(),
        duration: String::new(),
        duration_secs: None,
        views: String::new(),
        published: String::new(),
        thumb: format!("/api/yt/thumb/{id}"),
    }
}

fn parse_yt_dlp_search_items(stdout: &[u8]) -> Result<Vec<SearchItem>, String> {
    let root: Value =
        serde_json::from_slice(stdout).map_err(|e| format!("Invalid yt-dlp JSON: {e}"))?;
    let entries: Vec<&Value> = match root.get("entries").and_then(Value::as_array) {
        Some(arr) => arr.iter().collect(),
        None => vec![&root],
    };

    let mut items = Vec::new();
    for entry in entries {
        let Some(id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !validate_video_id(id) {
            continue;
        }
        let title = entry
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Untitled")
            .to_string();
        let channel = entry
            .get("channel")
            .or_else(|| entry.get("uploader"))
            .or_else(|| entry.get("channel_name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let duration_secs = parse_duration_val(entry.get("duration"));
        items.push(SearchItem {
            id: id.to_string(),
            title,
            channel,
            duration: format_duration(duration_secs),
            duration_secs,
            views: String::new(),
            published: String::new(),
            thumb: format!("/api/yt/thumb/{id}"),
        });
    }
    Ok(items)
}

async fn handle_search(
    State(svc): State<Arc<YoutubeService>>,
    Query(query): Query<SearchQuery>,
) -> Response {
    if let Some(tok) = query.token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        return match search_youtube_continuation(&svc.http, tok).await {
            Ok((items, next_token)) => {
                (StatusCode::OK, Json(SearchResponse { items, next_token })).into_response()
            }
            Err(e) => json_error(StatusCode::BAD_GATEWAY, e),
        };
    }

    let q = query.q.unwrap_or_default();
    let q = q.trim();
    if q.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Query 'q' must not be empty");
    }

    let direct_id = if validate_video_id(q) {
        Some(q.to_string())
    } else {
        extract_video_id_from_url(q)
    };

    let cookies_path = svc.active_cookies_path();
    if let Some(id) = direct_id {
        if let Some(yt_dlp) = svc.yt_dlp.as_ref() {
            let mut cmd = yt_dlp_command(yt_dlp, cookies_path.as_deref());
            let watch_url = format!("https://www.youtube.com/watch?v={id}");
            cmd.args(["--dump-single-json", "--no-warnings", "--", &watch_url]);
            if let Ok(out) = run_yt_dlp(cmd, 15).await {
                if out.status.success() {
                    if let Ok(items) = parse_yt_dlp_search_items(&out.stdout) {
                        if !items.is_empty() {
                            return (
                                StatusCode::OK,
                                Json(SearchResponse {
                                    items,
                                    next_token: None,
                                }),
                            )
                                .into_response();
                        }
                    }
                }
            }
        }
        return (
            StatusCode::OK,
            Json(SearchResponse {
                items: vec![fallback_search_item(&id)],
                next_token: None,
            }),
        )
            .into_response();
    }

    let sp = build_search_sp(
        query.sort.as_deref(),
        query.dur.as_deref(),
        query.when.as_deref(),
    );
    if let Ok((items, next_token)) = search_youtube_web(&svc.http, q, sp.as_deref()).await {
        if !items.is_empty() {
            return (StatusCode::OK, Json(SearchResponse { items, next_token })).into_response();
        }
    }

    let Some(yt_dlp) = svc.yt_dlp.as_ref() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "yt-dlp not found");
    };
    let mut cmd = yt_dlp_command(yt_dlp, cookies_path.as_deref());
    cmd.args([
        "--dump-single-json",
        "--flat-playlist",
        "--no-warnings",
        "--default-search",
        "ytsearch20",
        "--",
        q,
    ]);

    let out = match run_yt_dlp(cmd, 15).await {
        Ok(o) => o,
        Err((status, msg)) => return json_error(status, msg),
    };
    if !out.status.success() {
        let err_txt = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return json_error(
            StatusCode::BAD_GATEWAY,
            if err_txt.is_empty() { "yt-dlp search failed".into() } else { err_txt },
        );
    }

    match parse_yt_dlp_search_items(&out.stdout) {
        Ok(items) => (
            StatusCode::OK,
            Json(SearchResponse {
                items,
                next_token: None,
            }),
        )
            .into_response(),
        Err(msg) => json_error(StatusCode::BAD_GATEWAY, msg),
    }
}

async fn handle_suggest(
    State(svc): State<Arc<YoutubeService>>,
    Query(query): Query<SearchQuery>,
) -> Response {
    let q = query.q.unwrap_or_default();
    let q = q.trim();
    if q.is_empty() {
        return (StatusCode::OK, Json(SuggestResponse { suggestions: Vec::new() })).into_response();
    }
    let url = format!(
        "https://suggestqueries.google.com/complete/search?client=firefox&ds=yt&hl=vi&gl=VN&q={}",
        percent_encode(q)
    );
    let suggestions = match svc
        .http
        .get(&url)
        .header(header::USER_AGENT, YT_WEB_UA)
        .timeout(Duration::from_secs(4))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => match resp.text().await {
            Ok(body) => parse_suggest_json(&body),
            Err(_) => Vec::new(),
        },
        _ => Vec::new(),
    };
    (StatusCode::OK, Json(SuggestResponse { suggestions })).into_response()
}

async fn handle_info(
    State(svc): State<Arc<YoutubeService>>,
    Path(id): Path<String>,
) -> Response {
    if !validate_video_id(&id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid video ID");
    }
    let url = format!("https://www.youtube.com/watch?v={id}&hl=vi&gl=VN");
    let resp = match svc
        .http
        .get(&url)
        .header(header::USER_AGENT, YT_WEB_UA)
        .header(header::ACCEPT_LANGUAGE, "vi-VN,vi;q=0.9")
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return json_error(StatusCode::BAD_GATEWAY, format!("YouTube info failed: {e}")),
    };
    if !resp.status().is_success() {
        return json_error(
            StatusCode::BAD_GATEWAY,
            format!("YouTube info HTTP {}", resp.status()),
        );
    }
    let html = match resp.text().await {
        Ok(h) => h,
        Err(e) => return json_error(StatusCode::BAD_GATEWAY, format!("Read error: {e}")),
    };
    match extract_watch_info_and_related(&html, &id) {
        Ok(info) => (StatusCode::OK, Json(info)).into_response(),
        Err(e) => json_error(StatusCode::BAD_GATEWAY, e),
    }
}

async fn handle_thumb(
    State(svc): State<Arc<YoutubeService>>,
    Path(id): Path<String>,
) -> Response {
    if !validate_video_id(&id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid video ID");
    }

    if let Some(cached) = svc.thumb_cache.lock().unwrap().get(&id).cloned() {
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "public, max-age=86400"),
            ],
            cached,
        )
            .into_response();
    }

    let url = format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg");
    let resp = match svc.http.get(&url).send().await {
        Ok(r) => r,
        Err(e) => return json_error(StatusCode::BAD_GATEWAY, format!("Thumbnail fetch failed: {e}")),
    };
    if !resp.status().is_success() {
        return json_error(StatusCode::NOT_FOUND, "Thumbnail not found");
    }
    let bytes = match resp.bytes().await {
        Ok(b) if !b.is_empty() => b.to_vec(),
        _ => return json_error(StatusCode::BAD_GATEWAY, "Empty thumbnail response"),
    };

    {
        let mut cache = svc.thumb_cache.lock().unwrap();
        if cache.len() >= THUMB_CACHE_MAX {
            if let Some(evict) = cache.keys().next().cloned() {
                cache.remove(&evict);
            }
        }
        cache.insert(id, bytes.clone());
    }

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        bytes,
    )
        .into_response()
}

fn parse_sponsor_segments(body: &str) -> Vec<SponsorSegment> {
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let seg = item.get("segment")?.as_array()?;
            let start = seg.first()?.as_f64()?;
            let end = seg.get(1)?.as_f64()?;
            if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
                return None;
            }
            let category = item.get("category")?.as_str()?.trim();
            if category.is_empty() {
                return None;
            }
            Some(SponsorSegment {
                start,
                end,
                category: category.to_string(),
            })
        })
        .collect()
}

async fn handle_sponsors(
    State(svc): State<Arc<YoutubeService>>,
    Path(id): Path<String>,
) -> Response {
    if !validate_video_id(&id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid video ID");
    }
    let url = format!(
        "https://sponsor.ajay.app/api/skipSegments?videoID={id}&categories=%5B%22sponsor%22%2C%22selfpromo%22%2C%22intro%22%2C%22outro%22%2C%22interaction%22%5D"
    );
    let segments = match svc.http.get(&url).timeout(Duration::from_secs(4)).send().await {
        Ok(resp) if resp.status().is_success() => match resp.text().await {
            Ok(body) => parse_sponsor_segments(&body),
            Err(_) => Vec::new(),
        },
        _ => Vec::new(),
    };
    (StatusCode::OK, Json(SponsorsResponse { segments })).into_response()
}

fn parse_yt_dlp_prepare(
    stdout: &str,
) -> Result<(String, String, String, Option<u64>, Vec<String>), String> {
    let lines: Vec<&str> = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let url_count = lines
        .iter()
        .rev()
        .take(2)
        .take_while(|l| l.starts_with("http://") || l.starts_with("https://"))
        .count();
    if url_count == 0 || lines.len() < url_count + 4 {
        return Err("Unexpected yt-dlp stream output".to_string());
    }
    let url_start = lines.len() - url_count;
    let duration_secs = parse_duration_str(lines[url_start - 1]);
    let acodec = lines[url_start - 2].to_string();
    let vcodec = lines[url_start - 3].to_string();
    let title = lines[..url_start - 3].join(" ");
    let urls = lines[url_start..].iter().map(|s| (*s).to_string()).collect();
    Ok((title, vcodec, acodec, duration_secs, urls))
}

fn push_ffmpeg_input(args: &mut Vec<String>, start: u64, url: &str) {
    if start > 0 {
        args.extend(["-ss".into(), start.to_string()]);
    }
    args.extend(["-i".into(), url.to_string()]);
}

fn build_ffmpeg_args(
    quality: &str,
    vcodec: &str,
    acodec: &str,
    urls: &[String],
    start: u64,
    seg_pattern: &StdPath,
    m3u8_path: &StdPath,
) -> (&'static str, Vec<String>) {
    let ac_lower = acodec.to_ascii_lowercase();
    let mut args: Vec<String> = vec![
        "-nostdin".into(),
        "-loglevel".into(),
        "error".into(),
        "-fflags".into(),
        "+genpts".into(),
    ];

    let mode = if quality == "audio" {
        push_ffmpeg_input(&mut args, start, &urls[0]);
        args.push("-vn".into());
        if ac_lower.starts_with("mp4a") || ac_lower.starts_with("aac") {
            args.extend(["-c:a".into(), "copy".into()]);
        } else {
            args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "128k".into()]);
        }
        "audio"
    } else {
        if urls.len() >= 2 {
            push_ffmpeg_input(&mut args, start, &urls[0]);
            push_ffmpeg_input(&mut args, start, &urls[1]);
            args.extend([
                "-map".into(),
                "0:v:0".into(),
                "-map".into(),
                "1:a:0".into(),
            ]);
        } else {
            push_ffmpeg_input(&mut args, start, &urls[0]);
        }

        let vc_lower = vcodec.to_ascii_lowercase();
        let is_h264 = vc_lower.starts_with("avc1") || vc_lower.starts_with("h264");
        let copy_audio = ac_lower.starts_with("mp4a")
            || ac_lower.starts_with("aac")
            || ac_lower.starts_with("mp3")
            || ac_lower == "na"
            || ac_lower == "unknown"
            || ac_lower == "none";

        if is_h264 {
            args.extend(["-c:v".into(), "copy".into()]);
            if !urls[0].to_ascii_lowercase().contains(".m3u8") {
                args.extend(["-bsf:v".into(), "h264_mp4toannexb".into()]);
            }
            if copy_audio {
                args.extend(["-c:a".into(), "copy".into()]);
            } else {
                args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "128k".into()]);
            }
            "copy"
        } else {
            args.extend([
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-profile:v".into(),
                "main".into(),
                "-level".into(),
                "3.1".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-vf".into(),
                "scale='min(1280,iw)':-2".into(),
                "-c:a".into(),
                "aac".into(),
                "-b:a".into(),
                "128k".into(),
            ]);
            "transcode"
        }
    };

    args.extend([
        "-avoid_negative_ts".into(),
        "make_zero".into(),
        "-f".into(),
        "hls".into(),
        "-hls_time".into(),
        "2".into(),
        "-hls_flags".into(),
        "independent_segments".into(),
        "-hls_list_size".into(),
        "0".into(),
        "-hls_playlist_type".into(),
        "event".into(),
        "-hls_segment_filename".into(),
        seg_pattern.to_string_lossy().into_owned(),
        m3u8_path.to_string_lossy().into_owned(),
    ]);

    (mode, args)
}

async fn is_hls_ready(m3u8_path: &StdPath, seg0_path: &StdPath, seg1_path: &StdPath) -> bool {
    let Ok(playlist) = tokio::fs::read_to_string(m3u8_path).await else {
        return false;
    };
    if !playlist.contains(".ts") {
        return false;
    }
    if tokio::fs::metadata(seg1_path).await.is_ok_and(|m| m.len() > 0) {
        return true;
    }
    playlist.contains("#EXT-X-ENDLIST")
        && tokio::fs::metadata(seg0_path).await.is_ok_and(|m| m.len() > 0)
}

async fn handle_prepare(
    State(svc): State<Arc<YoutubeService>>,
    Path(id): Path<String>,
    Query(query): Query<PrepareQuery>,
) -> Response {
    if !validate_video_id(&id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid video ID");
    }
    let quality = match query.quality.as_deref() {
        None | Some("360") => "360",
        Some("720") => "720",
        Some("audio") => "audio",
        Some(_) => return json_error(StatusCode::BAD_REQUEST, "Quality must be 360, 720, or audio"),
    };
    let start = query.start.unwrap_or(0).min(86400);
    let Some(yt_dlp) = svc.yt_dlp.as_ref() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "yt-dlp not found");
    };
    let Some(ffmpeg) = svc.ffmpeg.as_ref() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "ffmpeg not found");
    };

    let _guard = svc.prepare_lock.lock().await;
    svc.kill_active_ffmpeg().await;

    let hls_root = hls_root_dir();
    let _ = tokio::fs::remove_dir_all(&hls_root).await;

    let cache_key = format!("{id}_{quality}");
    let cached = svc
        .stream_cache
        .lock()
        .unwrap()
        .get(&cache_key)
        .filter(|c| c.cached_at.elapsed() < STREAM_CACHE_TTL)
        .cloned();

    let (title, vcodec, acodec, duration_secs, urls) = if let Some(c) = cached {
        (c.title, c.vcodec, c.acodec, c.duration_secs, c.urls)
    } else {
        let fmt = match quality {
            "audio" => "bestaudio[acodec^=mp4a][protocol^=http][protocol!=m3u8_native][protocol!=m3u8]/bestaudio[acodec^=mp4a]/bestaudio",
            "720" => "bestvideo[vcodec^=avc1][height<=720][fps<=30][protocol^=http][protocol!=m3u8_native][protocol!=m3u8]+bestaudio[acodec^=mp4a][protocol^=http][protocol!=m3u8_native][protocol!=m3u8]/bestvideo[vcodec^=avc1][height<=720][fps<=30]+bestaudio/bestvideo[vcodec^=avc1][height<=720]+bestaudio/18/best[height<=720]/best",
            _ => "bestvideo[vcodec^=avc1][height<=360][protocol^=http][protocol!=m3u8_native][protocol!=m3u8]+bestaudio[acodec^=mp4a][protocol^=http][protocol!=m3u8_native][protocol!=m3u8]/18/bestvideo[vcodec^=avc1][height<=480]+bestaudio[acodec^=mp4a]/bestvideo[vcodec^=avc1][height<=480]+bestaudio/best[height<=480]/best",
        };
        let watch_url = format!("https://www.youtube.com/watch?v={id}");

        let cookies_path = svc.active_cookies_path();
        let mut cmd = yt_dlp_command(yt_dlp, cookies_path.as_deref());
        cmd.args([
            "--socket-timeout",
            "10",
            "--extractor-args",
            "youtube:skip=translated_subs",
        ]);
        cmd.args([
            "--no-playlist",
            "--no-warnings",
            "--print",
            "%(title)s",
            "--print",
            "%(vcodec)s",
            "--print",
            "%(acodec)s",
            "--print",
            "%(duration)s",
            "-g",
            "-f",
            fmt,
            "--",
            &watch_url,
        ]);

        let out = match run_yt_dlp(cmd, 55).await {
            Ok(o) => o,
            Err((status, msg)) => return json_error(status, msg),
        };
        if !out.status.success() {
            let err_txt = String::from_utf8_lossy(&out.stderr).trim().to_string();
            println!(
                "[YT] yt-dlp err (cookies={}): {}",
                cookies_path.is_some(),
                err_txt
            );
            let _ = std::io::Write::flush(&mut std::io::stdout());
            let snippet: String = err_txt
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(180)
                .collect();
            let err_lower = err_txt.to_ascii_lowercase();
            if err_lower.contains("sign in to confirm")
                || err_lower.contains("not a bot")
                || err_lower.contains("429")
                || err_lower.contains("bot")
            {
                let msg = if cookies_path.is_some() {
                    format!("YouTube từ chối cookies trên IP cloud (thử xuất lại từ tab ẩn danh rồi đóng tab, hoặc dùng qua PC): {snippet}")
                } else {
                    "YouTube đang chặn IP server cloud (bot-check). Hãy nạp Cookies ở nút ⚙ Cookies hoặc xem qua PC ở nhà.".to_string()
                };
                return json_error(StatusCode::BAD_GATEWAY, msg);
            }
            return json_error(
                StatusCode::BAD_GATEWAY,
                if snippet.is_empty() { "Failed to resolve video streams".into() } else { snippet },
            );
        }

        let parsed = match parse_yt_dlp_prepare(&String::from_utf8_lossy(&out.stdout)) {
            Ok(p) => p,
            Err(e) => return json_error(StatusCode::BAD_GATEWAY, e),
        };
        {
            let mut sc = svc.stream_cache.lock().unwrap();
            if sc.len() >= STREAM_CACHE_MAX {
                if let Some(evict) = sc.keys().next().cloned() {
                    sc.remove(&evict);
                }
            }
            sc.insert(
                cache_key.clone(),
                CachedStream {
                    title: parsed.0.clone(),
                    vcodec: parsed.1.clone(),
                    acodec: parsed.2.clone(),
                    duration_secs: parsed.3,
                    urls: parsed.4.clone(),
                    cached_at: Instant::now(),
                },
            );
        }
        parsed
    };

    let key = format!("{id}_{quality}_{start}");
    let session_dir = hls_root.join(&key);
    if let Err(e) = tokio::fs::create_dir_all(&session_dir).await {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to create HLS dir: {e}"));
    }

    let m3u8_path = session_dir.join("index.m3u8");
    let seg_pattern = session_dir.join("seg_%04d.ts");
    let seg0_path = session_dir.join("seg_0000.ts");
    let seg1_path = session_dir.join("seg_0001.ts");

    let (mode, args) = build_ffmpeg_args(
        quality,
        &vcodec,
        &acodec,
        &urls,
        start,
        &seg_pattern,
        &m3u8_path,
    );

    let mut child = match Command::new(ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, format!("ffmpeg spawn failed: {e}")),
    };

    let stderr_buf = Arc::new(Mutex::new(String::new()));
    if let Some(mut stderr) = child.stderr.take() {
        let buf_clone = stderr_buf.clone();
        tokio::spawn(async move {
            let mut chunk = [0u8; 1024];
            while let Ok(n) = stderr.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let mut guard = buf_clone.lock().await;
                if guard.len() < 4096 {
                    guard.push_str(&String::from_utf8_lossy(&chunk[..n]));
                }
            }
        });
    }

    *svc.active_ffmpeg.lock().await = Some(child);

    let deadline = Instant::now() + HLS_READY_TIMEOUT;
    loop {
        if is_hls_ready(&m3u8_path, &seg0_path, &seg1_path).await {
            return (
                StatusCode::OK,
                Json(PrepareResponse {
                    hls_url: format!("/api/yt/hls/{key}/index.m3u8"),
                    title,
                    mode,
                    duration_secs,
                    start,
                }),
            )
                .into_response();
        }

        let exited = {
            let mut guard = svc.active_ffmpeg.lock().await;
            match guard.as_mut() {
                Some(c) => match c.try_wait() {
                    Ok(Some(status)) => {
                        *guard = None;
                        Some(status.success())
                    }
                    Ok(None) => None,
                    Err(_) => Some(false),
                },
                None => Some(false),
            }
        };

        if let Some(success) = exited {
            if success && is_hls_ready(&m3u8_path, &seg0_path, &seg1_path).await {
                return (
                    StatusCode::OK,
                    Json(PrepareResponse {
                        hls_url: format!("/api/yt/hls/{key}/index.m3u8"),
                        title,
                        mode,
                        duration_secs,
                        start,
                    }),
                )
                    .into_response();
            }
            sleep(Duration::from_millis(50)).await;
            let err_msg = stderr_buf.lock().await.trim().to_string();
            if err_msg.contains("403") || err_msg.contains("404") {
                svc.stream_cache.lock().unwrap().remove(&cache_key);
            }
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                if err_msg.is_empty() {
                    "ffmpeg exited before producing HLS segments".into()
                } else {
                    format!("ffmpeg failed: {err_msg}")
                },
            );
        }

        if Instant::now() >= deadline {
            svc.kill_active_ffmpeg().await;
            return json_error(StatusCode::GATEWAY_TIMEOUT, "Timed out waiting for HLS stream");
        }
        sleep(HLS_POLL_INTERVAL).await;
    }
}

pub fn parse_byte_range(header: &str, total: usize) -> Option<(usize, usize)> {
    if total == 0 {
        return None;
    }
    let (unit, spec) = header.trim().split_once('=')?;
    if !unit.trim().eq_ignore_ascii_case("bytes") || spec.contains(',') {
        return None;
    }
    let (start_str, end_str) = spec.split_once('-')?;
    let start: usize = start_str.trim().parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_str.trim().is_empty() {
        total - 1
    } else {
        let parsed_end: usize = end_str.trim().parse().ok()?;
        if parsed_end < start {
            return None;
        }
        parsed_end.min(total - 1)
    };
    Some((start, end))
}

async fn handle_hls(
    Path((key, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if !validate_hls_key(&key) || !validate_hls_file(&file) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid HLS key or file name");
    }
    let path = hls_root_dir().join(&key).join(&file);
    let data = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return json_error(StatusCode::NOT_FOUND, "HLS segment not found");
        }
        Err(e) => {
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, format!("HLS read error: {e}"));
        }
    };

    let (content_type, cache_control) = if file == "index.m3u8" {
        ("application/vnd.apple.mpegurl", "no-cache")
    } else {
        ("video/mp2t", "public, max-age=3600")
    };

    let total = data.len();
    if let Some(range_val) = headers.get(header::RANGE) {
        let Some((start, end)) = range_val
            .to_str()
            .ok()
            .and_then(|s| parse_byte_range(s, total))
        else {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [
                    (header::CONTENT_RANGE, format!("bytes */{total}")),
                    (header::ACCEPT_RANGES, "bytes".to_string()),
                ],
            )
                .into_response();
        };
        let slice = data[start..=end].to_vec();
        let len = slice.len();
        return (
            StatusCode::PARTIAL_CONTENT,
            [
                (header::CONTENT_TYPE, content_type.to_string()),
                (header::CACHE_CONTROL, cache_control.to_string()),
                (header::ACCEPT_RANGES, "bytes".to_string()),
                (header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}")),
                (header::CONTENT_LENGTH, len.to_string()),
            ],
            slice,
        )
            .into_response();
    }

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, cache_control),
            (header::ACCEPT_RANGES, "bytes"),
        ],
        data,
    )
        .into_response()
}

async fn handle_cookies_status(State(svc): State<Arc<YoutubeService>>) -> Response {
    let (source, lines) = svc
        .cookies_state
        .lock()
        .unwrap()
        .as_ref()
        .map(|(_, src, lines)| (*src, *lines))
        .unwrap_or(("none", 0));
    (
        StatusCode::OK,
        Json(json!({ "configured": source != "none", "source": source, "lines": lines })),
    )
        .into_response()
}

async fn handle_cookies_save(
    State(svc): State<Arc<YoutubeService>>,
    Json(req): Json<CookiesSaveRequest>,
) -> Response {
    let lines = match validate_netscape_cookies(&req.text) {
        Ok(n) => n,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
    };
    let normalized = format!("{}\n", req.text.trim());
    let path = cookies_file_path();
    if let Err(e) = tokio::fs::write(&path, normalized.as_bytes()).await {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, format!("Lỗi ghi cookies: {e}"));
    }
    *svc.cookies_state.lock().unwrap() = Some((path, "upload", lines));
    svc.stream_cache.lock().unwrap().clear();
    let base64 = encode_base64(normalized.as_bytes());
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "lines": lines, "base64": base64 })),
    )
        .into_response()
}

async fn handle_cookies_clear(State(svc): State<Arc<YoutubeService>>) -> Response {
    let _ = tokio::fs::remove_file(cookies_file_path()).await;
    *svc.cookies_state.lock().unwrap() = None;
    svc.stream_cache.lock().unwrap().clear();
    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_video_id() {
        assert!(validate_video_id("dQw4w9WgXcQ"));
        assert!(validate_video_id("a_B-1234567"));
        assert!(!validate_video_id(""));
        assert!(!validate_video_id("short"));
        assert!(!validate_video_id("toolong12345"));
        assert!(!validate_video_id("bad/chars12"));
        assert!(!validate_video_id("bad.chars12"));
    }

    #[test]
    fn test_extract_video_id_from_url() {
        assert_eq!(
            extract_video_id_from_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            Some("dQw4w9WgXcQ".into())
        );
        assert_eq!(
            extract_video_id_from_url("https://m.youtube.com/watch?app=desktop&v=dQw4w9WgXcQ&t=12s"),
            Some("dQw4w9WgXcQ".into())
        );
        assert_eq!(
            extract_video_id_from_url("https://youtu.be/dQw4w9WgXcQ?si=xyz"),
            Some("dQw4w9WgXcQ".into())
        );
        assert_eq!(
            extract_video_id_from_url("https://www.youtube.com/shorts/a_B-1234567?feature=share"),
            Some("a_B-1234567".into())
        );
        assert_eq!(
            extract_video_id_from_url("https://www.youtube.com/watch?v=too_short"),
            None
        );
        assert_eq!(
            extract_video_id_from_url("lofi hip hop beats"),
            None
        );
    }

    #[test]
    fn test_validate_hls_key_and_file() {
        assert!(validate_hls_key("dQw4w9WgXcQ_720_0"));
        assert!(validate_hls_key("dQw4w9WgXcQ_audio_86400"));
        assert!(validate_hls_key("abc-123_XYZ"));
        assert!(validate_hls_key(&"a".repeat(48)));
        assert!(!validate_hls_key(""));
        assert!(!validate_hls_key(".."));
        assert!(!validate_hls_key("a/b"));
        assert!(!validate_hls_key("a\\b"));
        assert!(!validate_hls_key(&"a".repeat(49)));

        assert!(validate_hls_file("index.m3u8"));
        assert!(validate_hls_file("seg_0000.ts"));
        assert!(validate_hls_file("seg_1234.ts"));
        assert!(!validate_hls_file("../index.m3u8"));
        assert!(!validate_hls_file("seg_000.ts"));
        assert!(!validate_hls_file("seg_00000.ts"));
        assert!(!validate_hls_file("seg_abcd.ts"));
        assert!(!validate_hls_file("other.mp4"));
    }

    #[test]
    fn test_parse_yt_dlp_prepare() {
        let live = "lofi radio\navc1.4D401F\nNA\nNA\nhttps://v.example/a.m3u8\nhttps://a.example/b.m3u8\n";
        let (t, vc, ac, dur, urls) = parse_yt_dlp_prepare(live).unwrap();
        assert_eq!(t, "lofi radio");
        assert_eq!(vc, "avc1.4D401F");
        assert_eq!(ac, "NA");
        assert_eq!(dur, None);
        assert_eq!(urls.len(), 2);

        let single = "single\navc1.42001E\nmp4a.40.2\n212.6\nhttps://v.example/18.mp4\n";
        let (t, vc, ac, dur, urls) = parse_yt_dlp_prepare(single).unwrap();
        assert_eq!(t, "single");
        assert_eq!(vc, "avc1.42001E");
        assert_eq!(ac, "mp4a.40.2");
        assert_eq!(dur, Some(213));
        assert_eq!(urls.len(), 1);
    }

    #[test]
    fn test_build_ffmpeg_args_audio_and_seek() {
        let seg = StdPath::new("/tmp/seg_%04d.ts");
        let m3u8 = StdPath::new("/tmp/index.m3u8");
        let urls = vec!["https://a.example/m4a".to_string()];

        let (mode, args) = build_ffmpeg_args("audio", "none", "mp4a.40.2", &urls, 120, seg, m3u8);
        assert_eq!(mode, "audio");
        assert!(args.windows(3).any(|w| w == ["-ss", "120", "-i"]));
        assert!(args.contains(&"-vn".to_string()));
        assert!(args.windows(2).any(|w| w == ["-c:a", "copy"]));

        let (mode, args) = build_ffmpeg_args("audio", "none", "opus", &urls, 0, seg, m3u8);
        assert_eq!(mode, "audio");
        assert!(!args.contains(&"-ss".to_string()));
        assert!(args.windows(4).any(|w| w == ["-c:a", "aac", "-b:a", "128k"]));

        let dual = vec!["https://v.example/v".into(), "https://a.example/a".into()];
        let (mode, args) = build_ffmpeg_args("360", "avc1.4d401e", "mp4a.40.2", &dual, 45, seg, m3u8);
        assert_eq!(mode, "copy");
        assert_eq!(args.windows(3).filter(|w| *w == ["-ss", "45", "-i"]).count(), 2);
    }

    #[test]
    fn test_parse_sponsor_segments() {
        let json = r#"[
            {"segment": [12.5, 45.2], "category": "sponsor"},
            {"segment": [0.0, 5.0], "category": "intro"},
            {"segment": [50.0, 40.0], "category": "outro"},
            {"segment": [-1.0, 2.0], "category": "sponsor"},
            {"segment": [10.0, 20.0], "category": ""}
        ]"#;
        let segs = parse_sponsor_segments(json);
        assert_eq!(
            segs,
            vec![
                SponsorSegment { start: 12.5, end: 45.2, category: "sponsor".into() },
                SponsorSegment { start: 0.0, end: 5.0, category: "intro".into() },
            ]
        );
        assert!(parse_sponsor_segments("not json").is_empty());
        assert!(parse_sponsor_segments("[]").is_empty());
    }

    #[test]
    fn test_decode_base64() {
        assert_eq!(decode_base64("SGVsbG8=").as_deref(), Some(b"Hello".as_slice()));
        assert_eq!(decode_base64("TWE=\n").as_deref(), Some(b"Ma".as_slice()));
        assert_eq!(decode_base64("TQ==").as_deref(), Some(b"M".as_slice()));
        assert_eq!(decode_base64("SGVs=bG8="), None);
        assert_eq!(decode_base64("!!!"), None);
    }

    #[test]
    fn test_parse_byte_range() {
        assert_eq!(parse_byte_range("bytes=0-1", 100), Some((0, 1)));
        assert_eq!(parse_byte_range("bytes=10-", 100), Some((10, 99)));
        assert_eq!(parse_byte_range("bytes=0-999", 100), Some((0, 99)));
        assert_eq!(parse_byte_range("bytes=100-", 100), None);
        assert_eq!(parse_byte_range("bytes=5-2", 100), None);
        assert_eq!(parse_byte_range("bytes=-5", 100), None);
        assert_eq!(parse_byte_range("bytes=0-1,2-3", 100), None);
        assert_eq!(parse_byte_range("items=0-1", 100), None);
        assert_eq!(parse_byte_range("bytes=abc-def", 100), None);
        assert_eq!(parse_byte_range("bytes=", 100), None);
        assert_eq!(parse_byte_range("bytes=0-0", 0), None);
    }

    #[test]
    fn test_parse_duration_str() {
        assert_eq!(parse_duration_str("3:45"), Some(225));
        assert_eq!(parse_duration_str("1:02:03"), Some(3723));
        assert_eq!(parse_duration_str(""), None);
        assert_eq!(parse_duration_str("NA"), None);
        assert_eq!(parse_duration_str("212.6"), Some(213));
    }

    #[test]
    fn test_extract_yt_initial_data_search() {
        let html = r#"<!doctype html><html><head></head><body><script>var ytInitialData = {"contents":{"twoColumnSearchResultsRenderer":{"primaryContents":{"sectionListRenderer":{"contents":[{"itemSectionRenderer":{"contents":[{"videoRenderer":{"videoId":"dQw4w9WgXcQ","title":{"runs":[{"text":"Test };</script> Video"}]},"ownerText":{"runs":[{"text":"RickChannel"}]},"lengthText":{"simpleText":"3:45"},"shortViewCountText":{"simpleText":"1,5 Tr lượt xem"},"publishedTimeText":{"simpleText":"2 năm trước"}}},{"videoRenderer":{"videoId":"a_B-1234567","title":{"simpleText":"Live Stream"},"longBylineText":{"runs":[{"text":"LiveChan"}]}}},{"videoRenderer":{"videoId":"bad","title":{"simpleText":"Skip Me"}}}]}},{"continuationItemRenderer":{"continuationEndpoint":{"continuationCommand":{"token":"CONT_TOK_1"}}}}]}}}}};</script></body></html>"#;
        let (items, tok) = extract_yt_initial_data_search(html).unwrap();
        assert_eq!(tok.as_deref(), Some("CONT_TOK_1"));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "dQw4w9WgXcQ");
        assert_eq!(items[0].title, "Test };</script> Video");
        assert_eq!(items[0].channel, "RickChannel");
        assert_eq!(items[0].duration, "3:45");
        assert_eq!(items[0].duration_secs, Some(225));
        assert_eq!(items[0].views, "1,5 Tr lượt xem");
        assert_eq!(items[0].published, "2 năm trước");
        assert_eq!(items[0].thumb, "/api/yt/thumb/dQw4w9WgXcQ");
        assert_eq!(items[1].id, "a_B-1234567");
        assert_eq!(items[1].title, "Live Stream");
        assert_eq!(items[1].channel, "LiveChan");
        assert_eq!(items[1].duration, "");
        assert_eq!(items[1].duration_secs, None);
    }

    #[test]
    fn test_build_search_sp_and_suggest_and_continuation() {
        assert_eq!(build_search_sp(None, None, None), None);
        assert_eq!(build_search_sp(Some("relevance"), Some("any"), Some("any")), None);
        assert!(build_search_sp(Some("date"), None, None).is_some());
        assert!(build_search_sp(Some("views"), Some("long"), Some("week")).is_some());

        let sugg = parse_suggest_json(r#"["conan",["conan","conan movie","conan 1097","  "]]"#);
        assert_eq!(sugg, vec!["conan", "conan movie", "conan 1097"]);
        assert!(parse_suggest_json("bad").is_empty());

        let cont = serde_json::json!({
            "onResponseReceivedCommands": [{
                "appendContinuationItemsAction": {
                    "continuationItems": [
                        {"itemSectionRenderer": {"contents": [
                            {"videoRenderer": {"videoId": "qTCOMOFCKgM", "title": {"simpleText": "Next Vid"}, "lengthText": {"simpleText": "12:00"}}}
                        ]}},
                        {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "CONT_TOK_2"}}}}
                    ]
                }
            }]
        });
        let (items, next) = extract_continuation_search(&cont);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "qTCOMOFCKgM");
        assert_eq!(next.as_deref(), Some("CONT_TOK_2"));
    }

    #[test]
    fn test_extract_watch_info_and_related() {
        let html = r#"<script>var ytInitialData = {"contents":{"twoColumnWatchNextResults":{"results":{"results":{"contents":[{"videoPrimaryInfoRenderer":{"title":{"runs":[{"text":"Clip Test"}]},"viewCount":{"videoViewCountRenderer":{"viewCount":{"simpleText":"1.000 lượt xem"}}},"dateText":{"simpleText":"1 thg 1, 2026"}}},{"videoSecondaryInfoRenderer":{"owner":{"videoOwnerRenderer":{"title":{"runs":[{"text":"TestChan"}]},"subscriberCountText":{"simpleText":"10 N người đăng ký"}}},"attributedDescription":{"content":"Hello\nWorld"}}}]}},"secondaryResults":{"secondaryResults":{"results":[{"itemSectionRenderer":{"contents":[{"lockupViewModel":{"contentId":"siVuilRpmPc","contentImage":{"thumbnailViewModel":{"overlays":[{"thumbnailOverlayBadgeViewModel":{"thumbnailBadges":[{"thumbnailBadgeViewModel":{"text":"4:20"}}]}}]}},"metadata":{"lockupMetadataViewModel":{"title":{"content":"Related Lockup"},"metadata":{"contentMetadataViewModel":{"metadataRows":[{"metadataParts":[{"text":{"content":"Chill Chan"}}]},{"metadataParts":[{"text":{"content":"5 N"}},{"text":{"content":"2 giờ trước"}}]}]}}}}}},{"compactVideoRenderer":{"videoId":"a_B-1234567","title":{"simpleText":"Related Compact"},"shortBylineText":{"runs":[{"text":"Compact Chan"}]},"lengthText":{"simpleText":"2:10"}}}]}}]}}}}};</script>"#;
        let info = extract_watch_info_and_related(html, "KIvToUOc2Tc").unwrap();
        assert_eq!(info.title, "Clip Test");
        assert_eq!(info.views, "1.000 lượt xem");
        assert_eq!(info.date, "1 thg 1, 2026");
        assert_eq!(info.channel, "TestChan");
        assert_eq!(info.subs, "10 N người đăng ký");
        assert_eq!(info.description, "Hello\nWorld");
        assert_eq!(info.related.len(), 2);
        assert_eq!(info.related[0].id, "siVuilRpmPc");
        assert_eq!(info.related[0].duration, "4:20");
        assert_eq!(info.related[0].views, "5 N");
        assert_eq!(info.related[0].published, "2 giờ trước");
        assert_eq!(info.related[1].id, "a_B-1234567");
    }

    #[test]
    fn test_cookies_validation_and_base64() {
        let raw = b"# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tabc123\n#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1900000000\tHSID\txyz\n";
        let b64 = encode_base64(raw);
        assert_eq!(decode_base64(&b64).as_deref(), Some(raw.as_slice()));

        let text = std::str::from_utf8(raw).unwrap();
        assert_eq!(validate_netscape_cookies(text), Ok(2));
        assert!(validate_netscape_cookies("").is_err());
        assert!(validate_netscape_cookies("just random text without tabs").is_err());
        assert!(validate_netscape_cookies("# only comment\n").is_err());
    }

    #[test]
    fn test_parse_env_cookies_value() {
        let raw = "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tabc123\n";
        let b64 = encode_base64(raw.as_bytes());
        let quoted_b64 = format!("  \"{b64}\"  ");
        assert_eq!(parse_env_cookies_value(&quoted_b64).map(|(_, l)| l), Some(1));
        assert_eq!(parse_env_cookies_value(raw).map(|(_, l)| l), Some(1));
        assert_eq!(parse_env_cookies_value("   "), None);
        assert_eq!(parse_env_cookies_value("not-valid-b64-or-netscape"), None);
    }
}
