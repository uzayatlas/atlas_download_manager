//! Glue from the front door to `atlas-engine`: the routes of `Endpoints.kt` (`setupRouting`),
//! answered as Ktor answers them. The parsing and the handler are in `crate::integration`.

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::add::Taken;
use crate::integration::{self, Context};
use crate::original::{self, Original};

/// `route` is the route as wired (`/ping`, or `*`), `params` its path parameters.
pub async fn handle(route: &str, _params: HashMap<String, String>, req: Request) -> Response {
    let ctx = integration::context();
    // Ktor picks the route by path and method first: any other method is 405, an unknown path 404.
    let (method, required) = match route {
        "/ping" | "/add" => (Method::POST, false),
        "/queues" => (Method::GET, false),
        "/start-headless-download" => (Method::POST, true),
        _ => return empty(StatusCode::NOT_FOUND),
    };
    if req.method() != method {
        return empty(StatusCode::METHOD_NOT_ALLOWED);
    }
    let key = req
        .headers()
        .get("x-api-key")
        .map(|v| v.as_bytes().to_vec());
    if !integration::authorized(&ctx.settings(), key.as_deref(), required) {
        return empty(StatusCode::UNAUTHORIZED);
    }
    match route {
        "/ping" => text(StatusCode::OK, "pong".to_string()),
        "/queues" => text(
            StatusCode::OK,
            integration::queues_json(&ctx.queues.models()),
        ),
        "/add" => add(&ctx.original, req).await,
        _ => headless(ctx, req).await,
    }
}

/// `post("/add")`: the downloads open the Slint add windows, one download silently when asked;
/// several open the multi-item window, which Kotlin opens for silent adds too. Only while the
/// Kotlin app is the window (`ATLAS_UI=kotlin`) they go to it.
async fn add(original: &Original, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) => bytes,
        Err(e) => return text(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let (items, options) = match integration::add_items(&String::from_utf8_lossy(&bytes)) {
        Ok(add) => add,
        Err(message) => return text(StatusCode::INTERNAL_SERVER_ERROR, message),
    };
    match add_by_gui(&items, &options) {
        Taken::Yes => text(StatusCode::OK, "OK".to_string()),
        Taken::Closing => text(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the app is closing".to_string(),
        ),
        Taken::NotOurs => {
            let req = Request::from_parts(parts, Body::from(bytes));
            original::proxy(State(original.clone()), req).await
        }
    }
}

/// `addDownloadByGui`: the window of the downloads, or their silent add.
pub fn add_by_gui(items: &[integration::Source], options: &integration::AddOptions) -> Taken {
    let request = match distinct_count(items) {
        0 => return Taken::Yes,
        1 => crate::add::Request::One(
            source_of(&items[0]),
            options.silent_add.then_some(options.silent_start),
        ),
        _ => crate::add::Request::Many(items.iter().map(source_of).collect()),
    };
    crate::add::request(request)
}

/// `post("/start-headless-download")`: `IntegrationHandlerImp.addDownload` on the engine.
async fn headless(ctx: &Context, req: Request) -> Response {
    let bytes = match axum::body::to_bytes(req.into_body(), usize::MAX).await {
        Ok(bytes) => bytes,
        Err(e) => return text(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let task = match integration::parse_task(&String::from_utf8_lossy(&bytes)) {
        Ok(task) => task,
        Err(message) => return text(StatusCode::INTERNAL_SERVER_ERROR, message),
    };
    match integration::add_download(
        &ctx.engine,
        &ctx.queues,
        &ctx.categories,
        &ctx.manual,
        &crate::integration::save_location(&ctx.settings().default_download_folder),
        task,
    ) {
        Ok(_) => text(StatusCode::OK, "OK".to_string()),
        Err(e) => text(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// `call.respondText`, and the text of an exception Ktor answers with 500.
fn text(status: StatusCode, body: String) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=UTF-8")],
        body,
    )
        .into_response()
}

fn empty(status: StatusCode) -> Response {
    status.into_response()
}

/// `distinctBy { it.credentials }` (an HTTP and an HLS link are never equal): more than one
/// decides the multi-item window.
fn distinct_count(items: &[integration::Source]) -> usize {
    type Key<'a> = (
        bool,
        &'a str,
        Option<&'a std::collections::BTreeMap<String, String>>,
    );
    let mut seen: Vec<Key> = Vec::new();
    for item in items {
        let f = item.fields();
        let hls = matches!(item, integration::Source::Hls(_));
        let key = (hls, f.link.as_str(), f.headers.as_ref());
        if !seen.contains(&key) {
            seen.push(key);
        }
    }
    seen.len()
}

fn source_of(item: &integration::Source) -> crate::add::Source {
    let f = item.fields();
    crate::add::Source {
        link: f.link.clone(),
        headers: f.headers.clone().unwrap_or_default(),
        download_page: f.download_page.clone(),
        suggested_name: f.suggested_name.clone(),
        hls: matches!(item, integration::Source::Hls(_)),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn post(body: &str) -> (StatusCode, String) {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/add")
            .body(Body::from(body.to_string()))
            .unwrap();
        let answer = add(&Original::absent(), req).await;
        let status = answer.status();
        let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The state of the UI is the process's: one test for all of it.
    #[tokio::test]
    async fn downloads_wait_for_the_window() {
        let ok = (StatusCode::OK, "OK".to_string());
        let one = r#"{"items":[{"link":"https://a.example/1.zip"}],"options":{"silentAdd":true,"silentStart":true}}"#;
        let many = r#"[{"link":"https://a.example/1.zip"},{"link":"https://a.example/2.zip"}]"#;
        let same = r#"[{"link":"https://a.example/1.zip"},{"link":"https://a.example/1.zip"}]"#;
        // Kotlin is the window, and here it does not run.
        assert_eq!(post(one).await.0, StatusCode::BAD_GATEWAY);
        assert_eq!(post("[]").await, ok);
        crate::add::expect_ui();
        for body in [one, many, same, "[]"] {
            assert_eq!(post(body).await, ok, "{body}");
        }
        assert_eq!(post("{").await.0, StatusCode::INTERNAL_SERVER_ERROR);
        let waiting: Vec<(usize, Option<bool>)> = crate::add::waiting()
            .into_iter()
            .map(|r| match r {
                crate::add::Request::One(_, silent) => (1, silent),
                crate::add::Request::Many(sources) => (sources.len(), None),
            })
            .collect();
        assert_eq!(waiting, [(1, Some(true)), (2, None), (1, None)]);
    }
}
