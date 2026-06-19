// nacl-proto: Shared gRPC/Protobuf definitions for external runtime coordination.

pub const GRAVITAS_PROTO_VERSION: &str = env!("CARGO_PKG_VERSION");

#[must_use]
pub const fn version() -> &'static str {
    GRAVITAS_PROTO_VERSION
}

// Include the generated protobuf code
#[allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
pub mod v1 {
    tonic::include_proto!("nacl.engine.v1");
}
