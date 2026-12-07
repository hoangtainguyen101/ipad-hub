use axum::{
    extract::State,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    net::TcpListener,
    path::PathBuf,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    process::{Child, Command},
    sync::{mpsc, oneshot, watch, Mutex, RwLock},
    time::{timeout, Duration},
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

const DEFAULT_WIDTH: u32 = 800;
const DEFAULT_HEIGHT: u32 = 520;

type CdpReply = oneshot::Sender<Result<Value, String>>;
type CdpCmd = (String, Value, Option<CdpReply>);

pub struct BrowserService {
    chrome_path: Option<PathBuf>,
    session: RwLock<Option<Arc<BrowserSession>>>,
    start_lock: Mutex<()>,
}

struct BrowserSession {
    pid: Option<u32>,
    child: Mutex<Option<Child>>,
    user_data_dir: PathBuf,
    cmd_tx: mpsc::UnboundedSender<CdpCmd>,
    frame: Arc<RwLock<Vec<u8>>>,
    frame_seq: watch::Sender<u64>,
    current_url: Arc<RwLock<String>>,
    size: RwLock<(u32, u32)>,
    alive: Arc<AtomicBool>,
    last_activity: Arc<AtomicU64>,
}

#[derive(Deserialize)]
struct OpenRequest {
    url: String,
}

#[derive(Serialize)]
struct OpenResponse {
    url: String,
    width: u32,
    height: u32,
}

#[derive(Serialize)]
struct StateResponse {
    running: bool,
    url: String,
    width: u32,
    height: u32,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum NavAction {
    Back,
    Forward,
    Reload,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
enum InputCmd {
    Click {
        x: f64,
        y: f64,
    },
    Scroll {
        x: f64,
        y: f64,
        dy: f64,
    },
    Text {
        text: String,
        #[serde(default)]
        enter: bool,
    },
    Key {
        key: String,
    },
    Nav {
        action: NavAction,
    },
    Resize {
        width: u32,
        height: u32,
    },
}

impl BrowserService {
    pub fn new() -> Self {
        Self {
            chrome_path: find_chrome(),
            session: RwLock::new(None),
            start_lock: Mutex::new(()),
        }
    }

    pub fn is_chrome_available(&self) -> bool {
        self.chrome_path.is_some()
    }

    pub async fn shutdown(&self) {
        let sess = self.session.write().await.take();
        if let Some(s) = sess {
            s.cleanup().await;
        }
    }

    async fn active_session(&self) -> Option<Arc<BrowserSession>> {
        let guard = self.session.read().await;
        guard.as_ref().filter(|s| s.alive.load(Ordering::SeqCst)).cloned()
    }

    async fn ensure_started(self: &Arc<Self>) -> Result<Arc<BrowserSession>, (StatusCode, String)> {
        if let Some(s) = self.active_session().await {
            return Ok(s);
        }
        let _guard = self.start_lock.lock().await;
        if let Some(s) = self.active_session().await {
            return Ok(s);
        }
        let dead = self.session.write().await.take();
        if let Some(dead) = dead {
            dead.cleanup().await;
        }
        let chrome = self.chrome_path.as_ref().ok_or((
            StatusCode::SERVICE_UNAVAILABLE,
            "Chrome/Edge executable not found".to_string(),
        ))?;
        let sess = Arc::new(
            BrowserSession::launch(chrome)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format_launch_error(cfg!(target_os = "linux"), &e)))?,
        );
        *self.session.write().await = Some(sess.clone());
        self.spawn_idle_reaper(&sess);
        Ok(sess)
    }

    fn spawn_idle_reaper(self: &Arc<Self>, sess: &Arc<BrowserSession>) {
        let svc_weak = Arc::downgrade(self);
        let sess_weak = Arc::downgrade(sess);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(15));
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let (Some(svc), Some(sess)) = (svc_weak.upgrade(), sess_weak.upgrade()) else {
                    break;
                };
                let alive = sess.alive.load(Ordering::SeqCst);
                let last = sess.last_activity.load(Ordering::SeqCst);
                if is_session_idle_or_dead(alive, last, unix_now_secs()) {
                    let mut guard = svc.session.write().await;
                    if guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &sess)) {
                        *guard = None;
                        drop(guard);
                        sess.cleanup().await;
                    }
                    break;
                }
            }
        });
    }
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_session_idle_or_dead(alive: bool, last_activity: u64, now: u64) -> bool {
    !alive || now.saturating_sub(last_activity) > 90
}

fn format_launch_error(is_linux: bool, err: &str) -> String {
    if is_linux {
        format!(
            "Không mở được Chrome (có thể thiếu RAM trên cloud miễn phí — hãy dùng Đọc Báo 60fps hoặc chạy qua PC): {err}"
        )
    } else {
        err.to_string()
    }
}

impl BrowserSession {
    async fn launch(chrome_path: &PathBuf) -> Result<Self, String> {
        let port = pick_free_port()?;
        let user_data_dir = std::env::temp_dir().join(format!("ipad-hub-chrome-{}", port));
        let mut cmd = Command::new(chrome_path);
        cmd.args([
            "--headless=new",
            &format!("--remote-debugging-port={}", port),
            "--remote-allow-origins=*",
            &format!("--window-size={},{}", DEFAULT_WIDTH, DEFAULT_HEIGHT),
            "--force-device-scale-factor=1",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--user-agent=Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            "--disable-blink-features=AutomationControlled",
            &format!("--user-data-dir={}", user_data_dir.display()),
        ]);
        #[cfg(target_os = "linux")]
        cmd.args([
            "--no-sandbox",
            "--disable-setuid-sandbox",
            "--disable-dev-shm-usage",
            "--disable-extensions",
            "--disable-sync",
            "--disable-background-networking",
            "--disable-default-apps",
            "--disable-translate",
            "--metrics-recording-only",
            "--mute-audio",
            "--no-zygote",
            "--renderer-process-limit=1",
            "--js-flags=--max-old-space-size=128",
        ]);
        let mut child = cmd
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("failed to spawn Chrome: {}", e))?;

        let pid = child.id();
        let ws_url = match wait_for_ws_url(port, &mut child).await {
            Ok(u) => u,
            Err(e) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = tokio::fs::remove_dir_all(&user_data_dir).await;
                return Err(e);
            }
        };

        let (ws_stream, _) = connect_async(&ws_url)
            .await
            .map_err(|e| format!("CDP WebSocket connect failed: {}", e))?;

        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let frame = Arc::new(RwLock::new(Vec::new()));
        let (frame_seq, _) = watch::channel(0u64);
        let current_url = Arc::new(RwLock::new(String::new()));
        let alive = Arc::new(AtomicBool::new(true));

        tokio::spawn(run_cdp_loop(
            ws_stream,
            cmd_rx,
            frame.clone(),
            frame_seq.clone(),
            current_url.clone(),
            alive.clone(),
        ));

        let sess = Self {
            pid,
            child: Mutex::new(Some(child)),
            user_data_dir,
            cmd_tx,
            frame,
            frame_seq,
            current_url,
            size: RwLock::new((DEFAULT_WIDTH, DEFAULT_HEIGHT)),
            alive,
            last_activity: Arc::new(AtomicU64::new(unix_now_secs())),
        };

        sess.call("Page.enable", json!({})).await?;
        sess.call(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": DEFAULT_WIDTH,
                "height": DEFAULT_HEIGHT,
                "deviceScaleFactor": 1,
                "mobile": false
            }),
        )
        .await?;
        sess.start_screencast(DEFAULT_WIDTH, DEFAULT_HEIGHT).await?;
        Ok(sess)
    }

    fn touch(&self) {
        self.last_activity.store(unix_now_secs(), Ordering::SeqCst);
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send((method.to_string(), params, Some(tx)))
            .map_err(|_| "CDP loop closed".to_string())?;
        timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| format!("CDP timeout on {}", method))?
            .map_err(|_| "CDP reply dropped".to_string())?
    }

    async fn start_screencast(&self, width: u32, height: u32) -> Result<(), String> {
        self.call(
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": 52,
                "maxWidth": width,
                "maxHeight": height,
                "everyNthFrame": 2
            }),
        )
        .await
        .map(|_| ())
    }

    async fn capture_screenshot(&self) -> Result<Vec<u8>, String> {
        let res = self
            .call(
                "Page.captureScreenshot",
                json!({ "format": "jpeg", "quality": 52 }),
            )
            .await?;
        let b64 = res
            .get("data")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "captureScreenshot missing data".to_string())?;
        let bytes = decode_base64(b64).map_err(|e| e.to_string())?;
        if !bytes.is_empty() {
            *self.frame.write().await = bytes.clone();
            self.frame_seq.send_modify(|n| *n += 1);
        }
        Ok(bytes)
    }

    async fn cleanup(&self) {
        self.alive.store(false, Ordering::SeqCst);
        if let Some(pid) = self.pid {
            #[cfg(windows)]
            {
                // Terminate full Chrome process tree so renderer/crashpad don't lock user-data-dir.
                let _ = Command::new("taskkill")
                    .args(["/F", "/T", "/PID", &pid.to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .await;
            }
        }
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        for _ in 0..3 {
            if tokio::fs::remove_dir_all(&self.user_data_dir).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

async fn run_cdp_loop<S>(
    ws_stream: S,
    mut cmd_rx: mpsc::UnboundedReceiver<CdpCmd>,
    frame: Arc<RwLock<Vec<u8>>>,
    frame_seq: watch::Sender<u64>,
    current_url: Arc<RwLock<String>>,
    alive: Arc<AtomicBool>,
) where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + Unpin,
{
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let mut pending: HashMap<u64, CdpReply> = HashMap::new();
    let mut next_id: u64 = 1;

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                let Some((method, params, reply)) = cmd else { break };
                let id = next_id;
                next_id += 1;
                if let Some(tx) = reply {
                    pending.insert(id, tx);
                }
                let payload = json!({ "id": id, "method": method, "params": params }).to_string();
                if ws_tx.send(Message::Text(payload.into())).await.is_err() {
                    break;
                }
            }
            msg = ws_rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                let Message::Text(txt) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&txt) else { continue };

                if let Some(id) = v.get("id").and_then(|x| x.as_u64()) {
                    if let Some(tx) = pending.remove(&id) {
                        if let Some(err) = v.get("error") {
                            let _ = tx.send(Err(err.to_string()));
                        } else {
                            let _ = tx.send(Ok(v.get("result").cloned().unwrap_or(Value::Null)));
                        }
                    }
                    continue;
                }

                let Some(method) = v.get("method").and_then(|x| x.as_str()) else { continue };
                let Some(params) = v.get("params") else { continue };

                if method == "Page.screencastFrame" {
                    if let Some(data) = params.get("data").and_then(|x| x.as_str()) {
                        if let Ok(bytes) = decode_base64(data) {
                            if !bytes.is_empty() {
                                *frame.write().await = bytes;
                                frame_seq.send_modify(|n| *n += 1);
                            }
                        }
                    }
                    if let Some(sid) = params.get("sessionId").cloned() {
                        let ack_id = next_id;
                        next_id += 1;
                        let ack = json!({
                            "id": ack_id,
                            "method": "Page.screencastFrameAck",
                            "params": { "sessionId": sid }
                        })
                        .to_string();
                        if ws_tx.send(Message::Text(ack.into())).await.is_err() {
                            break;
                        }
                    }
                } else if method == "Page.frameNavigated" {
                    if let Some(f) = params.get("frame") {
                        let is_root = f.get("parentId").map(|p| p.is_null()).unwrap_or(true);
                        if is_root {
                            if let Some(u) = f.get("url").and_then(|x| x.as_str()) {
                                if !u.is_empty() && u != "about:blank" {
                                    *current_url.write().await = u.to_string();
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    alive.store(false, Ordering::SeqCst);
    for (_, tx) in pending {
        let _ = tx.send(Err("CDP connection closed".to_string()));
    }
}

pub fn router(service: Arc<BrowserService>) -> Router {
    Router::new()
        .route("/api/browser/open", post(handle_open))
        .route("/api/browser/frame.jpg", get(handle_frame))
        .route("/api/browser/seq", get(handle_seq))
        .route("/api/browser/input", post(handle_input))
        .route("/api/browser/state", get(handle_state))
        .route("/api/browser/stop", post(handle_stop))
        .with_state(service)
}

async fn handle_open(
    State(svc): State<Arc<BrowserService>>,
    Json(req): Json<OpenRequest>,
) -> Response {
    let target_url = normalize_url(&req.url);
    if is_cloud_mode() && is_blocked_private_host(&target_url) {
        return err_resp(StatusCode::BAD_REQUEST, "Blocked private host");
    }
    let sess = match svc.ensure_started().await {
        Ok(s) => s,
        Err((code, msg)) => return err_resp(code, msg),
    };
    sess.touch();

    *sess.current_url.write().await = target_url.clone();
    let mut seq_rx = sess.frame_seq.subscribe();

    if let Err(e) = sess.call("Page.navigate", json!({ "url": target_url })).await {
        return err_resp(StatusCode::BAD_GATEWAY, e);
    }

    let got_frame = timeout(Duration::from_millis(1200), seq_rx.changed()).await.is_ok();
    let is_empty = sess.frame.read().await.is_empty();
    if !got_frame || is_empty {
        let _ = sess.capture_screenshot().await;
    }

    let url = sess.current_url.read().await.clone();
    let (width, height) = *sess.size.read().await;
    (StatusCode::OK, Json(OpenResponse { url, width, height })).into_response()
}

async fn handle_frame(State(svc): State<Arc<BrowserService>>) -> Response {
    let Some(sess) = svc.active_session().await else {
        return err_resp(StatusCode::SERVICE_UNAVAILABLE, "browser not running");
    };
    sess.touch();

    let mut bytes = sess.frame.read().await.clone();
    if bytes.is_empty() {
        match sess.capture_screenshot().await {
            Ok(captured) => bytes = captured,
            Err(e) => return err_resp(StatusCode::BAD_GATEWAY, e),
        }
    }

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "no-store, no-cache"),
        ],
        bytes,
    )
        .into_response()
}

async fn handle_seq(State(svc): State<Arc<BrowserService>>) -> Response {
    let payload = if let Some(sess) = svc.active_session().await {
        sess.touch();
        let seq = *sess.frame_seq.borrow();
        let url = sess.current_url.read().await.clone();
        let (width, height) = *sess.size.read().await;
        json!({ "running": true, "seq": seq, "url": url, "width": width, "height": height })
    } else {
        json!({ "running": false, "seq": 0u64, "url": "", "width": DEFAULT_WIDTH, "height": DEFAULT_HEIGHT })
    };
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(payload),
    )
        .into_response()
}

async fn handle_input(
    State(svc): State<Arc<BrowserService>>,
    Json(cmd): Json<InputCmd>,
) -> Response {
    let Some(sess) = svc.active_session().await else {
        return err_resp(StatusCode::SERVICE_UNAVAILABLE, "browser not running");
    };
    sess.touch();

    let mut seq_rx = sess.frame_seq.subscribe();
    if let Err((code, msg)) = dispatch_input(&sess, cmd).await {
        return err_resp(code, msg);
    }

    if !matches!(timeout(Duration::from_millis(180), seq_rx.changed()).await, Ok(Ok(()))) {
        let _ = sess.capture_screenshot().await;
    }

    let url = sess.current_url.read().await.clone();
    let seq = *sess.frame_seq.borrow();
    (StatusCode::OK, Json(json!({ "ok": true, "url": url, "seq": seq }))).into_response()
}

async fn handle_state(State(svc): State<Arc<BrowserService>>) -> Json<StateResponse> {
    if let Some(sess) = svc.active_session().await {
        let url = sess.current_url.read().await.clone();
        let (width, height) = *sess.size.read().await;
        Json(StateResponse {
            running: true,
            url,
            width,
            height,
        })
    } else {
        Json(StateResponse {
            running: false,
            url: String::new(),
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
        })
    }
}

async fn handle_stop(State(svc): State<Arc<BrowserService>>) -> Json<Value> {
    svc.shutdown().await;
    Json(json!({ "ok": true }))
}

async fn dispatch_input(sess: &BrowserSession, cmd: InputCmd) -> Result<(), (StatusCode, String)> {
    let bad_gw = |e: String| (StatusCode::BAD_GATEWAY, e);
    match cmd {
        InputCmd::Click { x, y } => {
            sess.call(
                "Input.dispatchMouseEvent",
                json!({ "type": "mouseMoved", "x": x, "y": y }),
            )
            .await
            .map_err(bad_gw)?;
            for kind in ["mousePressed", "mouseReleased"] {
                sess.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": kind,
                        "x": x,
                        "y": y,
                        "button": "left",
                        "clickCount": 1
                    }),
                )
                .await
                .map_err(bad_gw)?;
            }
        }
        InputCmd::Scroll { x, y, dy } => {
            sess.call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseWheel",
                    "x": x,
                    "y": y,
                    "deltaX": 0,
                    "deltaY": dy
                }),
            )
            .await
            .map_err(bad_gw)?;
        }
        InputCmd::Text { text, enter } => {
            if !text.is_empty() {
                sess.call("Input.insertText", json!({ "text": text }))
                    .await
                    .map_err(bad_gw)?;
            }
            if enter {
                send_key_press(sess, "Enter", "Enter", 13)
                    .await
                    .map_err(bad_gw)?;
            }
        }
        InputCmd::Key { key } => {
            let vk = key_to_vk(&key).ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("unsupported key: {}", key),
                )
            })?;
            send_key_press(sess, &key, &key, vk).await.map_err(bad_gw)?;
        }
        InputCmd::Nav { action } => match action {
            NavAction::Reload => {
                sess.call("Page.reload", json!({})).await.map_err(bad_gw)?;
            }
            NavAction::Back | NavAction::Forward => {
                let hist = sess
                    .call("Page.getNavigationHistory", json!({}))
                    .await
                    .map_err(bad_gw)?;
                let idx = hist
                    .get("currentIndex")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let target_idx = if action == NavAction::Back {
                    idx - 1
                } else {
                    idx + 1
                };
                if target_idx >= 0 {
                    if let Some(entry) = hist
                        .get("entries")
                        .and_then(|v| v.as_array())
                        .and_then(|arr| arr.get(target_idx as usize))
                    {
                        if let Some(entry_id) = entry.get("id").cloned() {
                            if let Some(u) = entry.get("url").and_then(|v| v.as_str()) {
                                *sess.current_url.write().await = u.to_string();
                            }
                            sess.call(
                                "Page.navigateToHistoryEntry",
                                json!({ "entryId": entry_id }),
                            )
                            .await
                            .map_err(bad_gw)?;
                        }
                    }
                }
            }
        },
        InputCmd::Resize { width, height } => {
            let w = width.clamp(320, 1440);
            let h = height.clamp(320, 1440);
            *sess.size.write().await = (w, h);
            sess.call(
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": w,
                    "height": h,
                    "deviceScaleFactor": 1,
                    "mobile": false
                }),
            )
            .await
            .map_err(bad_gw)?;
            let _ = sess.call("Page.stopScreencast", json!({})).await;
            sess.start_screencast(w, h).await.map_err(bad_gw)?;
        }
    }
    Ok(())
}

async fn send_key_press(
    sess: &BrowserSession,
    key: &str,
    code: &str,
    vk: u32,
) -> Result<(), String> {
    for kind in ["rawKeyDown", "keyUp"] {
        sess.call(
            "Input.dispatchKeyEvent",
            json!({
                "type": kind,
                "key": key,
                "code": code,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk
            }),
        )
        .await?;
    }
    Ok(())
}

fn key_to_vk(key: &str) -> Option<u32> {
    match key {
        "Backspace" => Some(8),
        "Tab" => Some(9),
        "Enter" => Some(13),
        "Escape" => Some(27),
        "ArrowLeft" => Some(37),
        "ArrowUp" => Some(38),
        "ArrowRight" => Some(39),
        "ArrowDown" => Some(40),
        _ => None,
    }
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn find_chrome() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("CHROME_PATH") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            let pb = PathBuf::from(trimmed);
            if pb.is_file() {
                return Some(pb);
            }
        }
    }
    let candidates = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/google-chrome",
        "/usr/bin/google-chrome-stable",
    ];
    candidates
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

fn pick_free_port() -> Result<u16, String> {
    let listener =
        TcpListener::bind("127.0.0.1:0").map_err(|e| format!("failed to bind ephemeral port: {}", e))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("failed to read local_addr: {}", e))?
        .port();
    Ok(port)
}

async fn wait_for_ws_url(port: u16, child: &mut Child) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .map_err(|e| format!("reqwest client error: {}", e))?;
    let url = format!("http://127.0.0.1:{}/json/list", port);

    for _ in 0..50 {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("Chrome exited prematurely with {}", status));
        }
        if let Ok(resp) = client.get(&url).send().await {
            if let Ok(bytes) = resp.bytes().await {
                if let Ok(Value::Array(targets)) = serde_json::from_slice(&bytes) {
                    if let Some(ws) = targets.iter().find_map(|t| {
                        let is_page = t.get("type").and_then(|v| v.as_str()) == Some("page");
                        let ws_url = t.get("webSocketDebuggerUrl").and_then(|v| v.as_str());
                        if is_page {
                            ws_url.map(str::to_string)
                        } else {
                            None
                        }
                    }) {
                        return Ok(ws);
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    Err("timed out waiting for Chrome DevTools target".to_string())
}

pub(crate) fn normalize_url(input: &str) -> String {
    let s = input.trim();
    if s.is_empty() {
        return "https://www.google.com".to_string();
    }
    let lower = s.to_ascii_lowercase();
    if ["file:", "chrome:", "javascript:", "data:", "about:", "view-source:"]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        return "https://www.google.com".to_string();
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return s.to_string();
    }
    if s.chars().any(|c| c.is_whitespace()) || !s.contains('.') {
        return format!("https://www.google.com/search?q={}", percent_encode(s));
    }
    format!("https://{}", s)
}

fn is_cloud_mode() -> bool {
    std::env::var("HUB_PIN")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
}

fn is_private_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6.to_ipv4_mapped().is_some_and(|v4| is_private_ip(std::net::IpAddr::V4(v4)))
        }
    }
}

fn is_blocked_private_host(url: &str) -> bool {
    let after_scheme = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty()
        || h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
    {
        return true;
    }
    h.parse::<std::net::IpAddr>().is_ok_and(is_private_ip)
}

fn percent_encode(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

fn decode_base64(input: &str) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    let mut saw_pad = false;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            saw_pad = true;
            continue;
        }
        if saw_pad {
            return Err("unexpected byte after base64 padding");
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("invalid base64 byte"),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_url() {
        assert_eq!(normalize_url(""), "https://www.google.com");
        assert_eq!(normalize_url("   "), "https://www.google.com");
        assert_eq!(normalize_url("https://example.com"), "https://example.com");
        assert_eq!(normalize_url("http://127.0.0.1:8080"), "http://127.0.0.1:8080");
        assert_eq!(normalize_url("vnexpress.net"), "https://vnexpress.net");
        assert_eq!(
            normalize_url("tin tuc"),
            "https://www.google.com/search?q=tin%20tuc"
        );
        assert_eq!(
            normalize_url("rust"),
            "https://www.google.com/search?q=rust"
        );
        for bad in [
            "file:///etc/passwd",
            "FILE://C:/Windows/win.ini",
            "chrome://settings",
            "javascript:alert(1)",
            "data:text/html,<h1>hi</h1>",
            "about:blank",
            "view-source:https://example.com",
        ] {
            assert_eq!(normalize_url(bad), "https://www.google.com", "failed for {bad}");
        }
    }

    #[test]
    fn test_blocked_private_host() {
        for bad in [
            "http://localhost:8080/",
            "https://sub.localhost/a",
            "http://127.0.0.1:8080",
            "http://127.1.2.3",
            "http://10.0.0.1",
            "http://172.16.0.1",
            "http://172.31.255.254",
            "http://192.168.1.1",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]:8080/",
            "http://0.0.0.0:8080/",
        ] {
            assert!(is_blocked_private_host(bad), "expected blocked: {bad}");
        }
        for ok in [
            "https://example.com",
            "http://172.32.0.1",
            "https://8.8.8.8",
        ] {
            assert!(!is_blocked_private_host(ok), "expected allowed: {ok}");
        }
    }

    #[test]
    fn test_decode_base64() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("YQ==").unwrap(), b"a");
        assert_eq!(decode_base64("YWI=").unwrap(), b"ab");
        assert_eq!(decode_base64("YWJj").unwrap(), b"abc");
        assert_eq!(decode_base64("SGVsbG8s\nIHdvcmxkIQ==").unwrap(), b"Hello, world!");
        assert!(decode_base64("YQ==a").is_err());
        assert!(decode_base64("Y@==").is_err());
    }

    #[test]
    fn test_input_cmd_deserialization() {
        let click: InputCmd = serde_json::from_str(r#"{"type":"click","x":120.5,"y":340}"#).unwrap();
        assert_eq!(click, InputCmd::Click { x: 120.5, y: 340.0 });

        let scroll: InputCmd =
            serde_json::from_str(r#"{"type":"scroll","x":500,"y":300,"dy":-150}"#).unwrap();
        assert_eq!(scroll, InputCmd::Scroll { x: 500.0, y: 300.0, dy: -150.0 });

        let text_default: InputCmd =
            serde_json::from_str(r#"{"type":"text","text":"hello"}"#).unwrap();
        assert_eq!(
            text_default,
            InputCmd::Text {
                text: "hello".to_string(),
                enter: false
            }
        );

        let text_enter: InputCmd =
            serde_json::from_str(r#"{"type":"text","text":"go","enter":true}"#).unwrap();
        assert_eq!(
            text_enter,
            InputCmd::Text {
                text: "go".to_string(),
                enter: true
            }
        );

        let key: InputCmd = serde_json::from_str(r#"{"type":"key","key":"Backspace"}"#).unwrap();
        assert_eq!(
            key,
            InputCmd::Key {
                key: "Backspace".to_string()
            }
        );

        let nav: InputCmd = serde_json::from_str(r#"{"type":"nav","action":"back"}"#).unwrap();
        assert_eq!(
            nav,
            InputCmd::Nav {
                action: NavAction::Back
            }
        );

        let resize: InputCmd =
            serde_json::from_str(r#"{"type":"resize","width":768,"height":900}"#).unwrap();
        assert_eq!(
            resize,
            InputCmd::Resize {
                width: 768,
                height: 900
            }
        );
    }

    #[tokio::test]
    async fn test_handle_seq() {
        let svc = Arc::new(BrowserService {
            chrome_path: None,
            session: RwLock::new(None),
            start_lock: Mutex::new(()),
        });
        let resp = handle_seq(State(svc.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
        let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            v,
            json!({ "running": false, "seq": 0, "url": "", "width": 800, "height": 520 })
        );

        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (frame_seq, _) = watch::channel(42u64);
        let sess = Arc::new(BrowserSession {
            pid: None,
            child: Mutex::new(None),
            user_data_dir: PathBuf::new(),
            cmd_tx,
            frame: Arc::new(RwLock::new(Vec::new())),
            frame_seq,
            current_url: Arc::new(RwLock::new("https://example.com".to_string())),
            size: RwLock::new((800, 520)),
            alive: Arc::new(AtomicBool::new(true)),
            last_activity: Arc::new(AtomicU64::new(0)),
        });
        *svc.session.write().await = Some(sess.clone());

        let resp = handle_seq(State(svc)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(sess.last_activity.load(Ordering::SeqCst) > 0);
        assert_eq!(resp.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
        let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            v,
            json!({ "running": true, "seq": 42, "url": "https://example.com", "width": 800, "height": 520 })
        );
    }

    #[test]
    fn test_idle_reaper_and_launch_error() {
        assert!(!is_session_idle_or_dead(true, 100, 190));
        assert!(is_session_idle_or_dead(true, 100, 191));
        assert!(is_session_idle_or_dead(false, 190, 190));

        let linux_err = format_launch_error(true, "oom");
        assert!(linux_err.contains("Không mở được Chrome"));
        assert!(linux_err.ends_with(": oom"));
        assert_eq!(format_launch_error(false, "oom"), "oom");
    }
}
