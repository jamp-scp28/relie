//! Dev entry point (start.ps1 runs it with `cargo run`). The server itself is in lib.rs.
#[tokio::main]
async fn main() {
    relie_server::start().await.2.await
}
