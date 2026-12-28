mod account;
mod answer;
mod apple_auth;
mod apple_callback;
mod auth_session;
mod debug;
mod device;
mod google_auth;
mod google_callback;
mod health;
pub(crate) mod iap;
mod internal;
mod login;
mod notifications;
mod preferences;
mod refresh;
mod register;
mod share;
mod subscription;

use std::sync::Arc;

use axum::extract::Request;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{delete, get, patch, post};
use axum::Router;
use http_body_util::BodyExt;
use tower_governor::governor::GovernorConfigBuilder;
use tower_governor::key_extractor::SmartIpKeyExtractor;
use tower_governor::GovernorLayer;

use crate::auth::auth_middleware;
use crate::AppState;

async fn log_errors(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let uri = req.uri().path().to_string();
    let response = next.run(req).await;
    let status = response.status();

    if status.is_client_error() || status.is_server_error() {
        let (parts, body) = response.into_parts();
        let bytes = body
            .collect()
            .await
            .map(http_body_util::Collected::to_bytes)
            .unwrap_or_default();
        let body_str = String::from_utf8_lossy(&bytes);
        tracing::error!("{} {} -> {} {}", method, uri, status, body_str);
        Response::from_parts(parts, axum::body::Body::from(bytes))
    } else {
        response
    }
}

#[allow(clippy::expect_used)]
pub fn router(state: AppState) -> Router<AppState> {
    // Rate limiter: 10 requests/minute per IP (burst 10, replenish 1 per 6 seconds)
    let rate_limit_config = Arc::new(
        GovernorConfigBuilder::default()
            .key_extractor(SmartIpKeyExtractor)
            .per_second(6)
            .burst_size(10)
            .finish()
            .expect("invalid rate limit config"),
    );

    let public = Router::new().route("/health", get(health::health));

    let rate_limited_auth = Router::new()
        .route(
            "/machines/pairing",
            post(crate::machines::api::begin_pairing),
        )
        .route(
            "/machines/pairing/poll",
            post(crate::machines::api::poll_pairing),
        )
        .route("/auth/register", post(register::register))
        .route("/auth/login", post(login::login))
        .route("/auth/refresh", post(refresh::refresh))
        .route("/auth/google", post(google_auth::google_auth))
        .route(
            "/auth/google/callback",
            get(google_callback::google_callback),
        )
        .route("/auth/apple", post(apple_auth::apple_auth))
        .route("/auth/apple/callback", post(apple_callback::apple_callback))
        .route(
            "/iap/app-store-notification",
            post(iap::app_store_notification),
        )
        .layer(GovernorLayer {
            config: rate_limit_config,
        });

    let auth_session_routes = Router::new()
        .route("/auth/session", post(auth_session::create_session))
        .route("/auth/session/{id}", get(auth_session::poll_session));

    let authenticated = Router::new()
        .merge(crate::machines::journal::owner_routes())
        .route(
            "/account/preferences",
            get(preferences::get_preferences).post(preferences::set_preferences),
        )
        .route(
            "/machines/push-token",
            post(crate::machines::api::push_token).delete(crate::machines::api::remove_push_token),
        )
        .route("/machines", get(crate::machines::api::list))
        .route(
            "/machines/pairing/approve",
            post(crate::machines::api::approve_pairing),
        )
        .route(
            "/machines/{id}/grants",
            get(crate::machines::api::grants)
                .post(crate::machines::api::grant)
                .delete(crate::machines::api::revoke_grant),
        )
        .route("/devices/pair", post(device::pair))
        .route("/devices", get(device::list))
        .route("/devices/{id}", delete(device::remove))
        .route("/subscription/status", get(subscription::status))
        .route("/iap/verify-receipt", post(iap::verify_receipt))
        .route("/notifications/history", get(notifications::history))
        .route("/debug/test-push", post(debug::test_push))
        .route("/api/answer", post(answer::answer))
        .route("/shares", post(share::add))
        .route("/shares", get(share::list))
        .route("/shares/{id}", delete(share::remove))
        .route("/shares/{id}", patch(share::update))
        .route("/account", delete(account::delete_account))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    let internal = Router::new()
        .route("/_internal/dispatch", post(internal::dispatch))
        .layer(middleware::from_fn_with_state(
            state,
            internal::internal_secret_middleware,
        ));

    public
        .merge(
            Router::new()
                .route(
                    "/v1/machines/{id}/journal/context",
                    post(crate::machines::journal::query),
                )
                .layer(axum::extract::DefaultBodyLimit::max(32 * 1024)),
        )
        .merge(rate_limited_auth)
        .merge(auth_session_routes)
        .merge(authenticated)
        .merge(internal)
        .layer(middleware::from_fn(log_errors))
}
