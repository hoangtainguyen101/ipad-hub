use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
};
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    sync::Semaphore,
    time::{timeout, Duration},
};

const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const MAX_HTML_BYTES: usize = 2_000_000;
const MAX_IMAGE_BYTES: usize = 3_000_000;
const MAX_LINKS: usize = 25;
const MAX_IMAGES: usize = 8;
const MAX_IMG_CACHE: usize = 32;
const MIN_LINK_TEXT_LEN: usize = 18;

pub struct ReaderService {
    http: reqwest::Client,
    ffmpeg: Option<PathBuf>,
    ffmpeg_sem: Semaphore,
    img_cache: Mutex<HashMap<String, (String, Vec<u8>)>>,
}

#[derive(Deserialize)]
struct UrlQuery {
    url: Option<String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ReaderLink {
    pub text: String,
    pub url: String,
}

#[derive(Debug, Serialize)]
pub struct FetchResponse {
    pub url: String,
    pub title: String,
    pub html: String,
    pub links: Vec<ReaderLink>,
}

impl ReaderService {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .user_agent(CHROME_UA)
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            ffmpeg: find_ffmpeg(),
            ffmpeg_sem: Semaphore::new(1),
            img_cache: Mutex::new(HashMap::new()),
        }
    }
}

pub fn router(service: Arc<ReaderService>) -> Router {
    Router::new()
        .route("/api/reader/fetch", get(handle_fetch))
        .route("/api/reader/img", get(handle_img))
        .with_state(service)
}

fn json_error(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn find_ffmpeg() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("FFMPEG_PATH") {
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
    if let Some(found) = find_on_path("ffmpeg") {
        return Some(found);
    }

    let mut fallbacks = Vec::new();
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        fallbacks.push(PathBuf::from(local_app).join("Microsoft\\WinGet\\Links\\ffmpeg.exe"));
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        fallbacks.push(PathBuf::from(profile).join("scoop\\shims\\ffmpeg.exe"));
    }
    fallbacks.push(PathBuf::from("C:\\ProgramData\\chocolatey\\bin\\ffmpeg.exe"));
    fallbacks.push(PathBuf::from("C:\\ffmpeg\\bin\\ffmpeg.exe"));
    fallbacks.push(PathBuf::from("C:\\Program Files\\ffmpeg\\bin\\ffmpeg.exe"));
    fallbacks.into_iter().find(|p| p.is_file())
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

pub fn normalize_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL must not be empty".into());
    }

    let lower = trimmed.to_ascii_lowercase();
    let candidate = if lower.starts_with("http://") || lower.starts_with("https://") {
        trimmed.to_string()
    } else if trimmed.contains("://") {
        return Err("Only http and https URLs are allowed".into());
    } else {
        let before_path = trimmed.split(['/', '?', '#']).next().unwrap_or(trimmed);
        if let Some((_, after_colon)) = before_path.split_once(':') {
            // Distinguish `host:8080` from non-http schemes like `javascript:...` or `data:...`.
            if !after_colon.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
                return Err("Only http and https URLs are allowed".into());
            }
        }
        if trimmed.contains('.') && !trimmed.chars().any(char::is_whitespace) {
            format!("https://{trimmed}")
        } else {
            return Err("Invalid URL".into());
        }
    };

    let parsed = Url::parse(&candidate).map_err(|_| "Invalid URL".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("Only http and https URLs are allowed".into());
    }
    Ok(parsed)
}

fn is_public_ipv4(v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    !(v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        || octets[0] == 0)
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ipv4(v4);
            }
            let seg0 = v6.segments()[0];
            let unique_local = (seg0 & 0xfe00) == 0xfc00;
            let link_local = (seg0 & 0xffc0) == 0xfe80;
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || unique_local
                || link_local)
        }
    }
}

pub fn is_safe_public_url(url_str: &str) -> bool {
    let Ok(url) = Url::parse(url_str) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(raw_host) = url.host_str() else {
        return false;
    };
    let host = raw_host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return false;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return is_public_ip(ip);
    }
    true
}

async fn verify_dns_public(url: &Url) -> Result<(), (StatusCode, String)> {
    if !is_safe_public_url(url.as_str()) {
        return Err((StatusCode::BAD_REQUEST, "Blocked private or local URL".into()));
    }
    let host = url
        .host_str()
        .unwrap_or_default()
        .trim_start_matches('[')
        .trim_end_matches(']');
    if host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("DNS lookup failed: {e}")))?;

    let mut any = false;
    for addr in addrs {
        any = true;
        if !is_public_ip(addr.ip()) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Blocked private or local IP address".into(),
            ));
        }
    }
    if !any {
        return Err((StatusCode::BAD_REQUEST, "DNS returned no addresses".into()));
    }
    Ok(())
}

async fn fetch_safe(
    svc: &ReaderService,
    raw_url: &str,
    max_bytes: usize,
    truncate_on_limit: bool,
) -> Result<(Url, HeaderMap, Vec<u8>), (StatusCode, String)> {
    let mut current = normalize_url(raw_url).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    for _ in 0..=5 {
        verify_dns_public(&current).await?;
        let mut resp = svc
            .http
            .get(current.clone())
            .send()
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Fetch failed: {e}")))?;

        if resp.status().is_redirection() {
            let loc = resp
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| (StatusCode::BAD_GATEWAY, "Redirect without Location".into()))?;
            let next = current
                .join(loc)
                .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid redirect URL".into()))?;
            if !matches!(next.scheme(), "http" | "https") {
                return Err((StatusCode::BAD_REQUEST, "Blocked redirect scheme".into()));
            }
            current = next;
            continue;
        }

        if !resp.status().is_success() {
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("Upstream HTTP {}", resp.status().as_u16()),
            ));
        }

        let final_url = resp.url().clone();
        if !is_safe_public_url(final_url.as_str()) {
            return Err((StatusCode::BAD_REQUEST, "Blocked final URL".into()));
        }

        let headers = resp.headers().clone();
        let mut body = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Read error: {e}")))?
        {
            let remaining = max_bytes.saturating_sub(body.len());
            if chunk.len() > remaining {
                if truncate_on_limit {
                    body.extend_from_slice(&chunk[..remaining]);
                    break;
                }
                return Err((StatusCode::PAYLOAD_TOO_LARGE, "Response exceeds size limit".into()));
            }
            body.extend_from_slice(&chunk);
        }
        return Ok((final_url, headers, body));
    }

    Err((StatusCode::BAD_GATEWAY, "Too many redirects".into()))
}

async fn handle_fetch(
    State(svc): State<Arc<ReaderService>>,
    Query(query): Query<UrlQuery>,
) -> Response {
    let raw_url = query.url.unwrap_or_default();
    let (final_url, _, bytes) = match fetch_safe(&svc, &raw_url, MAX_HTML_BYTES, true).await {
        Ok(res) => res,
        Err((status, msg)) => return json_error(status, msg),
    };

    let raw_html = String::from_utf8_lossy(&bytes);
    let (title, html, links) = clean_html(&raw_html, &final_url);

    (
        StatusCode::OK,
        Json(FetchResponse {
            url: final_url.to_string(),
            title,
            html,
            links,
        }),
    )
        .into_response()
}

fn img_response(content_type: &str, bytes: Vec<u8>) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        bytes,
    )
        .into_response()
}

fn cache_image(svc: &ReaderService, key: String, content_type: &str, bytes: &[u8]) {
    let mut cache = svc.img_cache.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= MAX_IMG_CACHE && !cache.contains_key(&key) {
        if let Some(evict_key) = cache.keys().next().cloned() {
            cache.remove(&evict_key);
        }
    }
    cache.insert(key, (content_type.to_string(), bytes.to_vec()));
}

async fn handle_img(
    State(svc): State<Arc<ReaderService>>,
    Query(query): Query<UrlQuery>,
) -> Response {
    let raw_url = query.url.unwrap_or_default();
    let cache_key = match normalize_url(&raw_url) {
        Ok(u) => u.to_string(),
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    if let Some((cached_ct, cached_bytes)) = svc
        .img_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&cache_key)
        .cloned()
    {
        return img_response(&cached_ct, cached_bytes);
    }

    let (_, headers, bytes) = match fetch_safe(&svc, &cache_key, MAX_IMAGE_BYTES, false).await {
        Ok(res) => res,
        Err((status, msg)) => return json_error(status, msg),
    };

    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let is_webp_bytes = bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP");
    let is_avif_bytes = bytes.get(4..12).is_some_and(|s| s == b"ftypavif" || s == b"ftypavis");

    if ct.contains("webp") || ct.contains("avif") || is_webp_bytes || is_avif_bytes {
        let Some(ffmpeg) = svc.ffmpeg.as_ref() else {
            return json_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "ffmpeg not available for WebP/AVIF conversion",
            );
        };
        let _permit = match svc.ffmpeg_sem.acquire().await {
            Ok(p) => p,
            Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "ffmpeg semaphore closed"),
        };
        match transcode_to_jpeg(ffmpeg, &bytes).await {
            Ok(jpeg) => {
                cache_image(&svc, cache_key, "image/jpeg", &jpeg);
                return img_response("image/jpeg", jpeg);
            }
            Err(e) => return json_error(StatusCode::BAD_GATEWAY, e),
        }
    }

    let out_ct = if ct.contains("png") || bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if ct.contains("gif") || bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if ct.contains("jpeg") || ct.contains("jpg") || bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if ct.starts_with("image/") {
        "image/jpeg"
    } else {
        return json_error(StatusCode::BAD_GATEWAY, "Unsupported image content type");
    };

    cache_image(&svc, cache_key, out_ct, &bytes);
    img_response(out_ct, bytes)
}

async fn transcode_to_jpeg(ffmpeg: &PathBuf, input: &[u8]) -> Result<Vec<u8>, String> {
    let mut child = Command::new(ffmpeg)
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-vf",
            "scale='min(720,iw)':-2",
            "-f",
            "image2",
            "-vcodec",
            "mjpeg",
            "-q:v",
            "6",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Failed to spawn ffmpeg: {e}"))?;

    let stdin = child.stdin.take();
    let write_fut = async move {
        if let Some(mut s) = stdin {
            let _ = s.write_all(input).await;
            let _ = s.shutdown().await;
        }
    };

    let ((), wait_res) = timeout(Duration::from_secs(8), async {
        tokio::join!(write_fut, child.wait_with_output())
    })
    .await
    .map_err(|_| "ffmpeg image conversion timed out".to_string())?;
    let output = wait_res.map_err(|e| format!("ffmpeg wait failed: {e}"))?;

    if !output.status.success() || output.stdout.is_empty() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "ffmpeg image conversion failed".into()
        } else {
            format!("ffmpeg error: {err}")
        });
    }
    Ok(output.stdout)
}

pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            if semi <= 12 {
                let entity = &after[..semi];
                let decoded = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "#39" | "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ if entity.starts_with('#') => parse_numeric_entity(&entity[1..]),
                    _ => None,
                };
                if let Some(ch) = decoded {
                    out.push(ch);
                    rest = &after[semi + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn parse_numeric_entity(s: &str) -> Option<char> {
    let code = if let Some(hex) = s.strip_prefix('x').or_else(|| s.strip_prefix('X')) {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        s.parse::<u32>().ok()?
    };
    (code != 0).then(|| char::from_u32(code)).flatten()
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn is_strip_block(tag: &str) -> bool {
    matches!(
        tag,
        "script"
            | "style"
            | "noscript"
            | "svg"
            | "iframe"
            | "header"
            | "footer"
            | "nav"
            | "aside"
            | "form"
            | "button"
    )
}

fn is_kept_container(tag: &str) -> bool {
    matches!(
        tag,
        "h1" | "h2" | "h3" | "h4" | "p" | "blockquote" | "li" | "pre" | "strong" | "em" | "b" | "i"
    )
}

fn find_tag_end(s: &str, from: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = from;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

fn find_ascii_ci(haystack: &str, needle_lower: &str, from: usize) -> Option<usize> {
    let h = &haystack.as_bytes()[from..];
    let n = needle_lower.as_bytes();
    h.windows(n.len())
        .position(|w| w.eq_ignore_ascii_case(n))
        .map(|pos| from + pos)
}

fn extract_attr(attrs: &str, name: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let attr_name = &attrs[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let v = &attrs[v_start..i];
                if i < bytes.len() {
                    i += 1;
                }
                v
            } else {
                let v_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                &attrs[v_start..i]
            }
        } else {
            ""
        };
        if attr_name.eq_ignore_ascii_case(name) {
            return Some(decode_entities(val.trim()));
        }
    }
    None
}

fn resolve_http_url(base: &Url, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.to_ascii_lowercase().starts_with("data:")
        || trimmed.to_ascii_lowercase().starts_with("javascript:")
    {
        return None;
    }
    let joined = base.join(trimmed).ok()?;
    matches!(joined.scheme(), "http" | "https").then(|| joined.to_string())
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn clean_html(raw: &str, base_url: &Url) -> (String, String, Vec<ReaderLink>) {
    let mut title = String::new();
    let mut in_title = false;
    let mut title_buf = String::new();

    let mut html = String::new();
    let mut skip_stack: Vec<String> = Vec::new();
    let mut open_tags: Vec<String> = Vec::new();
    let mut active_link: Option<(String, String)> = None;
    let mut links: Vec<ReaderLink> = Vec::new();
    let mut seen_links: HashSet<String> = HashSet::new();
    let mut img_count: usize = 0;
    let mut pre_depth: usize = 0;

    let mut pos = 0;
    while pos < raw.len() {
        let Some(rel_lt) = raw[pos..].find('<') else {
            emit_text(
                &raw[pos..],
                skip_stack.is_empty(),
                in_title,
                pre_depth > 0,
                &mut title_buf,
                &mut html,
                &mut active_link,
            );
            break;
        };

        if rel_lt > 0 {
            emit_text(
                &raw[pos..pos + rel_lt],
                skip_stack.is_empty(),
                in_title,
                pre_depth > 0,
                &mut title_buf,
                &mut html,
                &mut active_link,
            );
        }
        let lt = pos + rel_lt;

        if raw[lt..].starts_with("<!--") {
            pos = raw[lt + 4..]
                .find("-->")
                .map(|end| lt + 4 + end + 3)
                .unwrap_or(raw.len());
            continue;
        }
        if raw[lt..].starts_with("<!") || raw[lt..].starts_with("<?") {
            pos = find_tag_end(raw, lt + 2).map(|e| e + 1).unwrap_or(raw.len());
            continue;
        }

        let Some(gt) = find_tag_end(raw, lt + 1) else {
            emit_text(
                &raw[lt..lt + 1],
                skip_stack.is_empty(),
                in_title,
                pre_depth > 0,
                &mut title_buf,
                &mut html,
                &mut active_link,
            );
            pos = lt + 1;
            continue;
        };

        let inner = raw[lt + 1..gt].trim();
        let is_close = inner.starts_with('/');
        let after_slash = if is_close { inner[1..].trim_start() } else { inner };
        let name_len = after_slash
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();

        if name_len == 0 {
            emit_text(
                "<",
                skip_stack.is_empty(),
                in_title,
                pre_depth > 0,
                &mut title_buf,
                &mut html,
                &mut active_link,
            );
            pos = lt + 1;
            continue;
        }

        let tag = after_slash[..name_len].to_ascii_lowercase();
        let attrs = &after_slash[name_len..];
        let self_closing = !is_close && attrs.trim_end().ends_with('/');
        pos = gt + 1;

        if tag == "title" && skip_stack.is_empty() && title.is_empty() {
            if !is_close && !self_closing {
                in_title = true;
                title_buf.clear();
            } else if is_close && in_title {
                in_title = false;
                title = collapse_whitespace(&decode_entities(&title_buf));
            }
            continue;
        }
        if in_title {
            continue;
        }

        if !is_close && (tag == "script" || tag == "style") && !self_closing {
            if skip_stack.is_empty() {
                let end_needle = format!("</{tag}");
                if let Some(close_start) = find_ascii_ci(raw, &end_needle, pos) {
                    if let Some(close_gt) = find_tag_end(raw, close_start + end_needle.len()) {
                        pos = close_gt + 1;
                        continue;
                    }
                }
                pos = raw.len();
            }
            continue;
        }

        if is_strip_block(&tag) {
            if !is_close && !self_closing {
                skip_stack.push(tag);
            } else if is_close {
                if let Some(idx) = skip_stack.iter().rposition(|t| t == &tag) {
                    skip_stack.truncate(idx);
                }
            }
            continue;
        }

        if !skip_stack.is_empty() {
            continue;
        }

        if tag == "br" && !is_close {
            html.push_str("<br>");
            continue;
        }

        if tag == "img" && !is_close {
            if img_count < MAX_IMAGES {
                let img_url = extract_attr(attrs, "data-src")
                    .and_then(|u| resolve_http_url(base_url, &u))
                    .or_else(|| extract_attr(attrs, "src").and_then(|u| resolve_http_url(base_url, &u)));
                if let Some(abs) = img_url {
                    html.push_str("<img src=\"/api/reader/img?url=");
                    html.push_str(&percent_encode(&abs));
                    html.push_str("\">");
                    img_count += 1;
                }
            }
            continue;
        }

        if tag == "a" {
            if !is_close && !self_closing {
                if active_link.is_none() {
                    if let Some(abs) =
                        extract_attr(attrs, "href").and_then(|u| resolve_http_url(base_url, &u))
                    {
                        html.push_str("<a href=\"#\" data-reader-url=\"");
                        html.push_str(&escape_html(&abs));
                        html.push_str("\">");
                        active_link = Some((abs, String::new()));
                    }
                }
            } else if is_close {
                if let Some((abs, text)) = active_link.take() {
                    html.push_str("</a>");
                    let clean_text = collapse_whitespace(&text);
                    if clean_text.len() >= MIN_LINK_TEXT_LEN
                        && links.len() < MAX_LINKS
                        && seen_links.insert(abs.clone())
                    {
                        links.push(ReaderLink {
                            text: clean_text,
                            url: abs,
                        });
                    }
                }
            }
            continue;
        }

        if is_kept_container(&tag) {
            if !is_close && !self_closing {
                if tag == "pre" {
                    pre_depth += 1;
                }
                html.push('<');
                html.push_str(&tag);
                html.push('>');
                open_tags.push(tag);
            } else if is_close {
                if let Some(idx) = open_tags.iter().rposition(|t| t == &tag) {
                    while open_tags.len() > idx {
                        if let Some(t) = open_tags.pop() {
                            if t == "pre" {
                                pre_depth = pre_depth.saturating_sub(1);
                            }
                            html.push_str("</");
                            html.push_str(&t);
                            html.push('>');
                        }
                    }
                }
            }
        }
    }

    if active_link.is_some() {
        html.push_str("</a>");
    }
    while let Some(t) = open_tags.pop() {
        html.push_str("</");
        html.push_str(&t);
        html.push('>');
    }

    (title, html.trim().to_string(), links)
}

fn emit_text(
    raw_text: &str,
    visible: bool,
    in_title: bool,
    in_pre: bool,
    title_buf: &mut String,
    html: &mut String,
    active_link: &mut Option<(String, String)>,
) {
    if in_title {
        title_buf.push_str(raw_text);
        return;
    }
    if !visible {
        return;
    }
    let decoded = decode_entities(raw_text);
    if in_pre {
        if let Some((_, link_text)) = active_link.as_mut() {
            link_text.push_str(&decoded);
        }
        html.push_str(&escape_html(&decoded));
        return;
    }
    let trimmed_ws = decoded.trim();
    if trimmed_ws.is_empty() {
        if !html.is_empty() && !html.ends_with([' ', '>']) {
            html.push(' ');
        }
        if let Some((_, link_text)) = active_link.as_mut() {
            if !link_text.is_empty() && !link_text.ends_with(' ') {
                link_text.push(' ');
            }
        }
        return;
    }
    let collapsed = collapse_whitespace(&decoded);
    let leading_space = decoded.starts_with(char::is_whitespace);
    let trailing_space = decoded.ends_with(char::is_whitespace);

    if leading_space && !html.is_empty() && !html.ends_with([' ', '>']) {
        html.push(' ');
    }
    html.push_str(&escape_html(&collapsed));
    if trailing_space {
        html.push(' ');
    }

    if let Some((_, link_text)) = active_link.as_mut() {
        if leading_space && !link_text.is_empty() && !link_text.ends_with(' ') {
            link_text.push(' ');
        }
        link_text.push_str(&collapsed);
        if trailing_space {
            link_text.push(' ');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_url() {
        assert_eq!(
            normalize_url("  vnexpress.net  ").unwrap().as_str(),
            "https://vnexpress.net/"
        );
        assert_eq!(
            normalize_url("http://example.com:8080/a").unwrap().as_str(),
            "http://example.com:8080/a"
        );
        assert!(normalize_url("").is_err());
        assert!(normalize_url("   ").is_err());
        assert!(normalize_url("not a url").is_err());
        assert!(normalize_url("ftp://example.com/file").is_err());
        assert!(normalize_url("file:///etc/passwd").is_err());
        assert!(normalize_url("javascript:alert(1)").is_err());
        assert!(normalize_url("data:text/html,hi").is_err());
    }

    #[test]
    fn test_ssrf_blocking() {
        let blocked = [
            "http://localhost/",
            "http://localhost:8080/api",
            "http://sub.localhost/test",
            "http://printer.local/",
            "http://metadata.google.internal/",
            "http://127.0.0.1:18080/",
            "http://127.0.1.1/",
            "http://10.0.0.1/",
            "http://172.16.0.1/",
            "http://172.31.255.254/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://0.0.0.0/",
            "http://0.1.2.3/",
            "http://[::1]/",
            "http://[fc00::1]/",
            "http://[fd12:3456::1]/",
            "http://[fe80::1]/",
            "http://[::ffff:127.0.0.1]/",
        ];
        for u in blocked {
            assert!(!is_safe_public_url(u), "expected blocked: {u}");
        }

        let allowed = [
            "https://vnexpress.net/",
            "http://example.com/path",
            "https://8.8.8.8/",
            "http://172.32.0.1/",
            "https://[2606:4700:4700::1111]/",
        ];
        for u in allowed {
            assert!(is_safe_public_url(u), "expected allowed: {u}");
        }
    }

    #[test]
    fn test_clean_html_and_relative_resolution() {
        let base = Url::parse("https://vnexpress.net/tin-tuc/bai-1.html").unwrap();
        let raw = r#"<!doctype html>
        <html>
        <head>
            <title>Tin tức &amp; Đời sống &#39;2026&#39;</title>
            <style>body { color: red; }</style>
            <script>if (a < b) { alert("xss"); }</script>
        </head>
        <body>
            <!-- secret comment -->
            <header><a href="/home">Trang chu rat dai de test bo loc nav</a></header>
            <nav><a href="/menu">Danh muc tin tuc nong hoi trong ngay</a></nav>
            <aside>Quang cao</aside>
            <form><button>Gui</button></form>
            <h1 class="title" onclick="evil()">Tiêu đề chính</h1>
            <p style="margin:0">Đoạn văn bản <strong>quan trọng</strong>.<br>Dòng mới</p>
            <img src="data:image/gif;base64,AAA" data-src="../anh/photo.png?w=800&amp;q=80" alt="x">
            <img src="/root.jpg">
            <a href="/thoi-su/bai-viet-moi.html" class="link">Bài viết thời sự nổi bật hôm nay</a>
            <a href="javascript:void(0)">Bấm vào đây để xem thêm chi tiết</a>
            <footer>Bản quyền</footer>
        </body>
        </html>"#;

        let (title, html, links) = clean_html(raw, &base);
        assert_eq!(title, "Tin tức & Đời sống '2026'");
        assert!(!html.contains("secret comment"));
        assert!(!html.contains("alert("));
        assert!(!html.contains("color: red"));
        assert!(!html.contains("Quang cao"));
        assert!(!html.contains("Bản quyền"));
        assert!(!html.contains("onclick"));
        assert!(!html.contains("style="));
        assert!(!html.contains("class="));
        assert!(!html.contains("javascript:"));
        assert!(html.contains("<h1>Tiêu đề chính</h1>"));
        assert!(html.contains("<p>Đoạn văn bản <strong>quan trọng</strong>.<br>Dòng mới</p>"));
        assert!(html.contains(
            r#"<img src="/api/reader/img?url=https%3A%2F%2Fvnexpress.net%2Fanh%2Fphoto.png%3Fw%3D800%26q%3D80">"#
        ));
        assert!(html.contains(
            r#"<img src="/api/reader/img?url=https%3A%2F%2Fvnexpress.net%2Froot.jpg">"#
        ));
        assert!(html.contains(
            r##"<a href="#" data-reader-url="https://vnexpress.net/thoi-su/bai-viet-moi.html">Bài viết thời sự nổi bật hôm nay</a>"##
        ));
        assert_eq!(
            links,
            vec![ReaderLink {
                text: "Bài viết thời sự nổi bật hôm nay".into(),
                url: "https://vnexpress.net/thoi-su/bai-viet-moi.html".into(),
            }]
        );
    }

    #[test]
    fn test_clean_html_caps_images_at_max() {
        let base = Url::parse("https://vnexpress.net/bai.html").unwrap();
        let mut raw = String::from("<html><body>");
        for i in 1..=12 {
            raw.push_str(&format!(r#"<p>Doan {i}</p><img src="/img/{i}.jpg">"#));
        }
        raw.push_str(r#"<a href="/next.html">Bai viet tiep theo rat hay</a></body></html>"#);

        let (_, html, links) = clean_html(&raw, &base);
        assert_eq!(html.matches("<img ").count(), MAX_IMAGES);
        assert!(html.contains("8.jpg"));
        assert!(!html.contains("9.jpg"));
        assert!(html.contains("Doan 12"));
        assert_eq!(links.len(), 1);
    }
}
