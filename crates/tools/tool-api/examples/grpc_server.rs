//! The tests' gRPC server on a port, to try the API Client's gRPC tab on:
//! `cargo run -p tool-api --example grpc_server --features testserver -- 50051`

use tool_api::grpc_testserver::{Reflection, serve};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let port = std::env::args().nth(1).and_then(|p| p.parse().ok());
    let addr = ([127, 0, 0, 1], port.unwrap_or(50051)).into();
    let (at, _) = serve(addr, Reflection::V1).await?;
    println!("gRPC on grpc://{at}");
    std::future::pending().await
}
