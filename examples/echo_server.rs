use axum::extract::Path;
use axum::routing::get;
use axum::Router;

async fn item(Path(id): Path<String>) -> String {
    format!("item {id}")
}

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route("/", get(|| async { "ok" }))
        .route("/item/{id}", get(item));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8099")
        .await
        .expect("cannot bind 127.0.0.1:8099");
    println!(
        "echo server listening on {}",
        listener.local_addr().unwrap()
    );
    axum::serve(listener, app).await.expect("server failed");
}
