//! Identifiant de requête de Kong dans les logs (ENF-11) : on lit la vraie ligne JSON produite.

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::Request;
use tower::ServiceExt;
use tracing_subscriber::fmt::MakeWriter;

use crate::common;

/// Logs écrits en mémoire, pour les relire dans le test.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Captured {
    type Writer = Captured;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Envoie `GET /v1/health` (avec l'en-tête de Kong s'il est donné) et renvoie la ligne de log
/// de fin de requête, en JSON, comme en production.
async fn response_log(request_id: Option<&str>) -> serde_json::Value {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_writer(captured.clone())
        .with_max_level(tracing::Level::INFO)
        .finish();
    // Abonné propre à ce test (le test tourne sur un seul fil).
    let _guard = tracing::subscriber::set_default(subscriber);

    let mut request = Request::builder().uri("/v1/health");
    if let Some(request_id) = request_id {
        request = request.header("x-kong-request-id", request_id);
    }
    common::app_without_database()
        .await
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();

    let output = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    output
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|line| line["fields"]["message"] == "finished processing request")
        .unwrap_or_else(|| panic!("pas de log de fin de requête : {output}"))
}

#[tokio::test]
async fn request_log_carries_the_kong_request_id() {
    let log = response_log(Some("3c6c2a1e9f0b4d6a8e7f5c4b3a2d1e0f")).await;

    assert_eq!(
        log["span"]["request_id"],
        "3c6c2a1e9f0b4d6a8e7f5c4b3a2d1e0f"
    );
    assert_eq!(log["span"]["method"], "GET");
    assert_eq!(log["span"]["uri"], "/v1/health");
    assert_eq!(log["fields"]["status"], 503);
}

#[tokio::test]
async fn request_log_without_kong_has_no_request_id() {
    let log = response_log(None).await;

    assert!(log["span"].get("request_id").is_none(), "{log}");
    assert_eq!(log["span"]["uri"], "/v1/health");
}

#[tokio::test]
async fn unexpected_request_id_is_not_logged() {
    let log = response_log(Some("id avec espaces")).await;

    assert!(log["span"].get("request_id").is_none(), "{log}");
}
