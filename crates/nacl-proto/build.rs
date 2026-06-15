fn main() -> Result<(), Box<dyn std::error::Error>> {
    tonic_build::configure()
        .compile(
            &["../../../nacl-proto-schema/proto/engine.proto"],
            &["../../../nacl-proto-schema/proto"],
        )?;
    Ok(())
}
