use crate::{
    audio, autostart,
    model::{AppConfig, Controller, Layout, Preset},
    runtime::AppState,
    wled,
};
use anyhow::anyhow;
use axum::{
    Json, Router,
    body::Body,
    extract::{
        Path, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use rust_embed::RustEmbed;
use serde::Serialize;
use std::sync::Arc;
use uuid::Uuid;

#[derive(RustEmbed)]
#[folder = "frontend/dist/"]
struct Assets;

#[derive(Debug)]
pub struct ApiError(anyhow::Error);
impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(value: E) -> Self {
        Self(value.into())
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": self.0.to_string()})),
        )
            .into_response()
    }
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/v1/config", get(get_config).put(put_config))
        .route(
            "/api/v1/controllers",
            get(list_controllers).post(create_controller),
        )
        .route(
            "/api/v1/controllers/{id}",
            put(update_controller).delete(delete_controller),
        )
        .route("/api/v1/layouts", get(list_layouts).post(create_layout))
        .route(
            "/api/v1/layouts/{id}",
            put(update_layout).delete(delete_layout),
        )
        .route("/api/v1/presets", get(list_presets).post(create_preset))
        .route(
            "/api/v1/presets/{id}",
            put(update_preset).delete(delete_preset),
        )
        .route("/api/v1/audio/endpoints", get(audio_endpoints))
        .route("/api/v1/controllers/inspect", post(inspect_controller))
        .route("/api/v1/controllers/health", post(controller_health))
        .route("/api/v1/controllers/discover", post(discover_controllers))
        .route("/api/v1/runtime/start", post(start_runtime))
        .route("/api/v1/runtime/stop", post(stop_runtime))
        .route("/api/v1/runtime/status", get(runtime_status))
        .route("/api/v1/live", get(live_socket))
        .fallback(get(static_asset))
        .with_state(state)
}

async fn get_config(State(s): State<Arc<AppState>>) -> Json<AppConfig> {
    Json(s.config.read().clone())
}
async fn put_config(
    State(s): State<Arc<AppState>>,
    Json(mut config): Json<AppConfig>,
) -> Result<Json<AppConfig>, ApiError> {
    config.normalize_controller_lengths();
    config.validate()?;
    if config.autostart != s.config.read().autostart {
        autostart::set(config.autostart)?;
    }
    *s.config.write() = config.clone();
    s.save()?;
    Ok(Json(config))
}
async fn list_controllers(State(s): State<Arc<AppState>>) -> Json<Vec<Controller>> {
    Json(s.config.read().controllers.clone())
}
async fn create_controller(
    State(s): State<Arc<AppState>>,
    Json(value): Json<Controller>,
) -> Result<Json<Controller>, ApiError> {
    mutate(&s, |c| c.controllers.push(value.clone()))?;
    Ok(Json(value))
}
async fn update_controller(
    State(s): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
    Json(value): Json<Controller>,
) -> Result<Json<Controller>, ApiError> {
    mutate(&s, |c| {
        replace(&mut c.controllers, id, value.clone(), |x| x.id)
    })?;
    Ok(Json(value))
}
async fn delete_controller(
    State(s): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    mutate(&s, |c| c.controllers.retain(|x| x.id != id))?;
    Ok(StatusCode::NO_CONTENT)
}
async fn list_layouts(State(s): State<Arc<AppState>>) -> Json<Vec<Layout>> {
    Json(s.config.read().layouts.clone())
}
async fn create_layout(
    State(s): State<Arc<AppState>>,
    Json(value): Json<Layout>,
) -> Result<Json<Layout>, ApiError> {
    mutate(&s, |c| c.layouts.push(value.clone()))?;
    Ok(Json(value))
}
async fn update_layout(
    State(s): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
    Json(value): Json<Layout>,
) -> Result<Json<Layout>, ApiError> {
    mutate(&s, |c| replace(&mut c.layouts, id, value.clone(), |x| x.id))?;
    Ok(Json(value))
}
async fn delete_layout(
    State(s): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    mutate(&s, |c| {
        c.layouts.retain(|x| x.id != id);
        c.presets.retain(|p| p.layout_id != id);
    })?;
    Ok(StatusCode::NO_CONTENT)
}
async fn list_presets(State(s): State<Arc<AppState>>) -> Json<Vec<Preset>> {
    Json(s.config.read().presets.clone())
}
async fn create_preset(
    State(s): State<Arc<AppState>>,
    Json(value): Json<Preset>,
) -> Result<Json<Preset>, ApiError> {
    mutate(&s, |c| c.presets.push(value.clone()))?;
    Ok(Json(value))
}
async fn update_preset(
    State(s): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
    Json(value): Json<Preset>,
) -> Result<Json<Preset>, ApiError> {
    mutate(&s, |c| replace(&mut c.presets, id, value.clone(), |x| x.id))?;
    Ok(Json(value))
}
async fn delete_preset(
    State(s): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    mutate(&s, |c| c.presets.retain(|x| x.id != id))?;
    Ok(StatusCode::NO_CONTENT)
}

fn mutate(state: &AppState, mutation: impl FnOnce(&mut AppConfig)) -> Result<(), ApiError> {
    let mut candidate = state.config.read().clone();
    mutation(&mut candidate);
    candidate.validate()?;
    *state.config.write() = candidate;
    state.save()?;
    Ok(())
}
fn replace<T>(values: &mut [T], id: Uuid, value: T, key: impl Fn(&T) -> Uuid) {
    if let Some(slot) = values.iter_mut().find(|x| key(x) == id) {
        *slot = value;
    }
}

#[derive(serde::Deserialize)]
struct HostInput {
    host: String,
}
async fn inspect_controller(
    Json(input): Json<HostInput>,
) -> Result<Json<wled::DiscoveredController>, ApiError> {
    Ok(Json(wled::inspect(&input.host).await?))
}
async fn controller_health(Json(input): Json<HostInput>) -> Result<StatusCode, ApiError> {
    wled::health(&input.host).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn discover_controllers() -> Json<Vec<wled::DiscoveredController>> {
    Json(wled::discover().await)
}
async fn audio_endpoints() -> Result<Json<Vec<audio::AudioEndpoint>>, ApiError> {
    Ok(Json(audio::endpoints().await?))
}
async fn start_runtime(State(s): State<Arc<AppState>>) -> Result<StatusCode, ApiError> {
    s.runtime.start().await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn stop_runtime(State(s): State<Arc<AppState>>) -> StatusCode {
    s.runtime.stop().await;
    StatusCode::NO_CONTENT
}
#[derive(Serialize)]
struct Status {
    running: bool,
}
async fn runtime_status(State(s): State<Arc<AppState>>) -> Json<Status> {
    Json(Status {
        running: s.runtime.is_running(),
    })
}

async fn live_socket(ws: WebSocketUpgrade, State(s): State<Arc<AppState>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| stream_live(socket, s))
}
async fn stream_live(mut socket: WebSocket, state: Arc<AppState>) {
    let mut receiver = state.runtime.subscribe();
    while let Ok(update) = receiver.recv().await {
        let Ok(json) = serde_json::to_string(&update) else {
            continue;
        };
        if socket.send(Message::Text(json.into())).await.is_err() {
            break;
        }
    }
}

async fn static_asset(uri: Uri) -> Result<Response, ApiError> {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let asset = Assets::get(path)
        .or_else(|| Assets::get("index.html"))
        .ok_or_else(|| anyhow!("Weboberfläche wurde noch nicht gebaut"))?;
    let mime = if path.ends_with(".js") {
        "text/javascript"
    } else if path.ends_with(".css") {
        "text/css"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else {
        "text/html; charset=utf-8"
    };
    Ok(([(header::CONTENT_TYPE, mime)], Body::from(asset.data)).into_response())
}
