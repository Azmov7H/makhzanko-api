pub mod auth_routes;

pub mod products;
pub mod customers;
pub mod suppliers;
pub mod warehouses;
pub mod users;
pub mod health;
pub mod sales;
pub mod purchases;
pub mod returns;
pub mod expenses;
pub mod installments;
pub mod accounting;
pub mod reports;
pub mod notifications;
pub mod activity_logs;

use axum::{
    Router,
    middleware as axum_middleware,
};
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

use crate::AppState;
use crate::auth::auth_middleware;

pub fn create_router(state: AppState) -> Router {
    // CORS — allow the Next.js frontend
    let cors = CorsLayer::new()
        .allow_origin(
            state.config.frontend_url
                .parse::<axum::http::HeaderValue>()
                .unwrap_or_else(|_| "http://localhost:3000".parse().unwrap())
        )
        .allow_methods([
            axum::http::Method::GET,
            axum::http::Method::POST,
            axum::http::Method::PUT,
            axum::http::Method::DELETE,
            axum::http::Method::PATCH,
            axum::http::Method::OPTIONS,
        ])
        .allow_headers([
            axum::http::header::AUTHORIZATION,
            axum::http::header::CONTENT_TYPE,
            axum::http::header::ACCEPT,
        ])
        .allow_credentials(true);

    // Rebuilt API surface (PostgreSQL). Mounted beside the MongoDB routes so
    // both can run during the migration; the frontend moves over increment by
    // increment and the old routes are deleted at the end.
    // Public routes (no auth required)
    let public_routes = Router::new()
        .merge(auth_routes::public_routes())
        .merge(health::routes());

    // Protected routes (auth required)
    let protected_routes = Router::new()
        .merge(auth_routes::protected_routes())
        .merge(products::routes())
        .merge(customers::routes())
        .merge(suppliers::routes())
        .merge(warehouses::routes())
        .merge(users::routes())
        .merge(sales::routes())
        .merge(purchases::routes())
        .merge(returns::routes())
        .merge(expenses::routes())
        .merge(installments::routes())
        .merge(accounting::routes())
        .merge(reports::routes())
        .merge(notifications::routes())
        .merge(activity_logs::routes())
        .layer(axum_middleware::from_fn_with_state(state.clone(), auth_middleware));

    let mut router = Router::new()
        .merge(public_routes)
        .merge(protected_routes);

    // The rebuilt endpoints only need PostgreSQL, so they are mounted only when
    // a pool exists.
    if let Some(pg) = state.pg.clone() {
        router = router.merge(crate::v1::routes(pg, state.config.clone()));
    }

    router
        .layer(cors)
        .layer(axum::middleware::from_fn(crate::middleware::rate_limit_middleware))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
