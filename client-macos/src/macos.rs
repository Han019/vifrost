use std::{error::Error, fs, time::Duration};

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use reqwest::{Client, Url};
use serde::Deserialize;
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::WindowBuilder,
};
use wry::WebViewBuilder;

const CONFIG_PATH: &str = "vifrost.local.toml";

#[derive(Deserialize)]
struct Config {
    client: ClientConfig,
}

#[derive(Deserialize)]
struct ClientConfig {
    host_url: String,
}

#[derive(Clone)]
struct Signaling {
    origin: String,
    offer_url: Url,
    http: Client,
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let config: Config = toml::from_str(
        &fs::read_to_string(CONFIG_PATH)
            .map_err(|error| format!("could not read {CONFIG_PATH}: {error}"))?,
    )
    .map_err(|error| format!("invalid {CONFIG_PATH}: {error}"))?;
    let mut offer_url = Url::parse(&config.client.host_url)
        .map_err(|error| format!("invalid client.host_url: {error}"))?;
    if !matches!(offer_url.scheme(), "http" | "https")
        || !offer_url.has_host()
        || !offer_url.username().is_empty()
        || offer_url.password().is_some()
        || offer_url.path() != "/"
        || offer_url.query().is_some()
        || offer_url.fragment().is_some()
    {
        return Err(
            "client.host_url must be an HTTP(S) origin such as http://192.0.2.10:8080".into(),
        );
    }
    offer_url.set_path("/offer");
    let http = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()?;
    let runtime = tokio::runtime::Runtime::new()?;
    let address = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let app = Router::new()
            .route("/", get(|| async { Html(include_str!("viewer.html")) }))
            .route("/offer", post(forward_offer))
            .layer(DefaultBodyLimit::max(64 * 1024))
            .with_state(Signaling {
                origin: format!("http://{address}"),
                offer_url,
                http,
            });
        tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, app).await {
                eprintln!("Local viewer: {error}");
            }
        });
        Ok::<_, std::io::Error>(address)
    })?;

    let events = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Vifrost")
        .with_inner_size(LogicalSize::new(1000.0, 620.0))
        .build(&events)?;
    let viewer_url = format!("http://{address}/");
    let webview = WebViewBuilder::new()
        .with_url(&viewer_url)
        .with_navigation_handler(move |url| url == viewer_url)
        .build(&window)?;

    events.run(move |event, _, flow| {
        let _keep_alive = (&runtime, &window, &webview);
        *flow = ControlFlow::Wait;
        if matches!(
            event,
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            }
        ) {
            *flow = ControlFlow::Exit;
        }
    });
}

async fn forward_offer(
    State(state): State<Signaling>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        != Some(&state.origin)
    {
        return StatusCode::FORBIDDEN.into_response();
    }

    let result = async {
        let response = state
            .http
            .post(state.offer_url)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await?;
        let status = response.status();
        Ok::<_, reqwest::Error>((status, response.bytes().await?))
    }
    .await;

    match result {
        Ok((status, answer)) => {
            (status, [(header::CONTENT_TYPE, "application/json")], answer).into_response()
        }
        Err(error) => (
            StatusCode::BAD_GATEWAY,
            format!("Could not reach Windows signaling: {}", error.without_url()),
        )
            .into_response(),
    }
}
