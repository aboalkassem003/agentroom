//! Per-IP rate limiting (token bucket via `tower_governor`), answered with our 429 envelope.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use axum::{Router, extract::ConnectInfo, http::Request, response::IntoResponse};
use tower_governor::{
    GovernorError, GovernorLayer, governor::GovernorConfigBuilder, key_extractor::KeyExtractor,
};

use crate::error::AppError;

/// Client IP: the first `X-Forwarded-For` entry when we sit behind a trusted proxy,
/// otherwise the TCP peer address.
#[derive(Debug, Clone, Copy)]
pub struct ClientIp {
    pub trust_proxy: bool,
}

impl KeyExtractor for ClientIp {
    type Key = IpAddr;

    fn extract<T>(&self, req: &Request<T>) -> Result<Self::Key, GovernorError> {
        let forwarded = self
            .trust_proxy
            .then(|| req.headers().get("x-forwarded-for"))
            .flatten()
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .and_then(|ip| ip.trim().parse().ok());
        let peer = || {
            req.extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(addr)| addr.ip())
        };
        // No address at all only happens in in-process tests; they share one bucket.
        Ok(forwarded
            .or_else(peer)
            .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)))
    }
}

/// Wraps every route in `router` with a per-IP limit: `burst` at once, then one per `every`.
pub fn limit<S: Clone + Send + Sync + 'static>(
    router: Router<S>,
    trust_proxy: bool,
    burst: u32,
    every: Duration,
) -> Router<S> {
    let config = GovernorConfigBuilder::default()
        .key_extractor(ClientIp { trust_proxy })
        .period(every)
        .burst_size(burst)
        .finish()
        .expect("rate limit burst and period must be non-zero");

    router.layer(
        GovernorLayer::new(Arc::new(config)).error_handler(|err| match err {
            GovernorError::TooManyRequests { wait_time, .. } => {
                AppError::RateLimited(wait_time.max(1)).into_response()
            }
            other => AppError::Internal(format!("rate limiter: {other}")).into_response(),
        }),
    )
}
