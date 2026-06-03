// nacl-proto: Shared gRPC/Protobuf definitions for external runtime coordination.

pub const GRAVITAS_PROTO_VERSION: &str = env!("CARGO_PKG_VERSION");

#[must_use]
pub const fn version() -> &'static str {
    GRAVITAS_PROTO_VERSION
}
