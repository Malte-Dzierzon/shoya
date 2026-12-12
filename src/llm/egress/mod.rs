//! Egress module entry.

pub mod config;
pub mod health;
pub mod pool;

pub use self::config::{EgressConfig, EgressStrategy};
pub use self::health::EndpointHealth;
pub use self::pool::{EndpointSlot, EgressPool, FailureKind, Routed, install_pool, pool_registry, route_client};