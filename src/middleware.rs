use axum::{
    extract::Request,
    middleware::Next,
    response::Response,
    http::StatusCode,
};
use dashmap::DashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::net::IpAddr;
use tokio::sync::OnceCell;

// Global rate limiter state
static RATE_LIMITER: OnceCell<Arc<DashMap<IpAddr, (u32, Instant)>>> = OnceCell::const_new();

pub async fn rate_limit_middleware(
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let limiter = RATE_LIMITER.get_or_init(|| async { Arc::new(DashMap::new()) }).await;
    
    // Extract IP from x-forwarded-for header (common behind Nginx/Load Balancers)
    let ip_str = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|h| h.to_str().ok())
        .map(|s| s.split(',').next().unwrap_or("").trim())
        .unwrap_or("127.0.0.1");

    let ip: IpAddr = ip_str.parse().unwrap_or_else(|_| "127.0.0.1".parse().unwrap());

    let max_requests = 100; // 100 requests per minute
    let window = Duration::from_secs(60);

    let mut entry = limiter.entry(ip).or_insert_with(|| (0, Instant::now()));

    if entry.1.elapsed() > window {
        // Reset window
        entry.0 = 1;
        entry.1 = Instant::now();
    } else if entry.0 >= max_requests {
        // Rate limit hit
        tracing::warn!(ip = %ip, "Rate limit exceeded");
        return Err(StatusCode::TOO_MANY_REQUESTS);
    } else {
        // Increment usage
        entry.0 += 1;
    }

    Ok(next.run(req).await)
}
