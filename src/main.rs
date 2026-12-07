mod browser;
mod reader;
mod youtube;

use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use std::{io::Write, net::UdpSocket, sync::Arc, time::Instant};

const NO_CACHE: &str = "no-cache, no-store, must-revalidate";

#[derive(Clone)]
struct AppState {
    yt: Arc<youtube::YoutubeService>,
    browser: Arc<browser::BrowserService>,
    lan_urls: Vec<String>,
    pin_token: Option<String>,
}

#[derive(Deserialize)]
struct LoginRequest {
    pin: String,
}

fn fnv1a_64(salt: &[u8], data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in salt.iter().chain(data.iter()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn pin_token(pin: &str) -> String {
    let h1 = fnv1a_64(b"ipad-hub-pin-v3-a:", pin.as_bytes());
    let h2 = fnv1a_64(b"ipad-hub-pin-v3-b:", pin.as_bytes());
    format!("{h1:016x}{h2:016x}")
}

fn cookie_value<'a>(cookie_header: &'a str, name: &str) -> Option<&'a str> {
    cookie_header.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        (k.trim() == name).then_some(v.trim())
    })
}

fn has_valid_pin_cookie(headers: &HeaderMap, expected_token: &str) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|s| cookie_value(s, "hub_pin") == Some(expected_token))
}

fn detect_lan_urls(port: u16) -> Vec<String> {
    let mut urls = Vec::new();
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip();
                if ip.is_ipv4() && !ip.is_loopback() {
                    urls.push(format!("http://{ip}:{port}"));
                }
            }
        }
    }
    urls.push(format!("http://127.0.0.1:{port}"));
    urls
}

async fn index_html() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, NO_CACHE),
        ],
        include_str!("../static/index.html"),
    )
}

async fn style_css() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, NO_CACHE),
        ],
        include_str!("../static/style.css"),
    )
}

async fn app_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "application/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, NO_CACHE),
        ],
        include_str!("../static/app.js"),
    )
}

async fn icon_png() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "image/png")],
        include_bytes!("../static/icon-180.png").as_slice(),
    )
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    Json(json!({
        "ok": true,
        "yt_dlp": state.yt.is_yt_dlp_available(),
        "ffmpeg": state.yt.is_ffmpeg_available(),
        "chrome": state.browser.is_chrome_available(),
        "lan_urls": state.lan_urls,
    }))
}

async fn auth_status(State(state): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    let (required, authed) = match &state.pin_token {
        Some(tok) => (true, has_valid_pin_cookie(&headers, tok)),
        None => (false, true),
    };
    Json(json!({ "required": required, "authed": authed }))
}

async fn auth_login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Response {
    let Some(expected) = &state.pin_token else {
        return (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    };
    if pin_token(&req.pin) != *expected {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Sai mã PIN" })),
        )
            .into_response();
    }
    let cookie = format!("hub_pin={expected}; Path=/; Max-Age=31536000; HttpOnly");
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "ok": true })),
    )
        .into_response()
}

async fn require_pin(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if let Some(expected) = &state.pin_token {
        let path = req.uri().path();
        let protected = path.starts_with("/api/yt/")
            || path.starts_with("/api/browser/")
            || path.starts_with("/api/reader/");
        if protected && !has_valid_pin_cookie(req.headers(), expected) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Cần nhập mã PIN" })),
            )
                .into_response();
        }
    }
    next.run(req).await
}

fn should_log(path: &str, status: StatusCode) -> bool {
    !(status == StatusCode::OK && (path == "/api/browser/seq" || path == "/api/health"))
}

async fn log_requests(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let uri = req.uri().to_string();
    let start = Instant::now();
    let res = next.run(req).await;
    let status = res.status();
    if should_log(&path, status) {
        println!(
            "[HTTP] {method} {uri} -> {} ({}ms)",
            status.as_u16(),
            start.elapsed().as_millis()
        );
        let _ = std::io::stdout().flush();
    }
    res
}

#[tokio::main]
async fn main() {
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8080);

    let yt = Arc::new(youtube::YoutubeService::new());
    let browser = Arc::new(browser::BrowserService::new());
    let reader = Arc::new(reader::ReaderService::new());
    let lan_urls = detect_lan_urls(port);
    let pin_token = std::env::var("HUB_PIN")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(|p| pin_token(&p));

    let state = AppState {
        yt: yt.clone(),
        browser: browser.clone(),
        lan_urls: lan_urls.clone(),
        pin_token: pin_token.clone(),
    };

    let app = Router::new()
        .route("/", get(index_html))
        .route("/style.css", get(style_css))
        .route("/app.js", get(app_js))
        .route("/icon-180.png", get(icon_png))
        .route("/api/health", get(health))
        .route("/api/auth/status", get(auth_status))
        .route("/api/auth/login", post(auth_login))
        .with_state(state.clone())
        .merge(youtube::router(yt.clone()))
        .merge(browser::router(browser.clone()))
        .merge(reader::router(reader))
        .layer(middleware::from_fn_with_state(state, require_pin))
        .layer(middleware::from_fn(log_requests));

    let bind_addr = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .unwrap_or_else(|e| panic!("Khong the mo cong {bind_addr}: {e}"));

    println!("==========================================");
    println!("  iPadOS Hub dang chay tai cong {port}");
    for url in &lan_urls {
        println!("  Mo tren iPad Safari: {url}");
    }
    println!(
        "  Cong cu: yt-dlp={} | ffmpeg={} | chrome={}",
        yt.is_yt_dlp_available(),
        yt.is_ffmpeg_available(),
        browser.is_chrome_available()
    );
    println!("  Nhan Ctrl+C de tat server.");
    println!("==========================================");
    let _ = std::io::stdout().flush();

    let _ = axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            println!("\nDang tat server va don dep tien trinh...");
        })
        .await;

    yt.shutdown().await;
    browser.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_ok_polling_logs() {
        assert!(!should_log("/api/browser/seq", StatusCode::OK));
        assert!(!should_log("/api/health", StatusCode::OK));
        assert!(should_log("/api/browser/seq", StatusCode::INTERNAL_SERVER_ERROR));
        assert!(should_log("/api/health", StatusCode::SERVICE_UNAVAILABLE));
        assert!(should_log("/app.js", StatusCode::OK));
    }

    #[test]
    fn pin_token_is_deterministic_hex() {
        let t1 = pin_token("1432");
        let t2 = pin_token("1432");
        assert_eq!(t1, t2);
        assert_eq!(t1.len(), 32);
        assert!(t1.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(t1, pin_token("1433"));
    }

    #[test]
    fn parses_hub_pin_cookie() {
        let tok = pin_token("1432");
        assert_eq!(cookie_value("foo=1; hub_pin=abc; bar=2", "hub_pin"), Some("abc"));
        assert_eq!(cookie_value("foo=1; bar=2", "hub_pin"), None);

        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("theme=dark; hub_pin={tok}; path=/").parse().unwrap(),
        );
        assert!(has_valid_pin_cookie(&headers, &tok));
        assert!(!has_valid_pin_cookie(&headers, "wrong"));
    }
}
