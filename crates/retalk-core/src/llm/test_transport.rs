//! HTTP/1.1 over in-memory streams for integration tests without permission
//! to bind loopback. Only enabled by retalk-app's dev-dependencies.
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use std::cell::RefCell;
use tokio::{
    io::{duplex, DuplexStream},
    sync::mpsc,
};

pub const BASE_URL: &str = "http://localhost:0/v1";

// Each current-thread Tokio test owns its listener, including parallel tests.
thread_local! {
    static SERVER: RefCell<Option<mpsc::UnboundedSender<DuplexStream>>> = const { RefCell::new(None) };
}

pub fn listen() -> mpsc::UnboundedReceiver<DuplexStream> {
    let (tx, rx) = mpsc::unbounded_channel();
    SERVER.with(|server| server.replace(Some(tx)));
    rx
}

pub(super) async fn send(builder: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
    let mut request: http::Request<reqwest::Body> = builder.build()?.try_into()?;
    // Use origin-form, just like a direct HTTP connection without a proxy.
    *request.uri_mut() = request.uri().path_and_query().unwrap().as_str().parse().unwrap();
    request.headers_mut().insert(http::header::HOST, "localhost:0".parse().unwrap());

    let (client, server) = duplex(64 * 1024);
    SERVER.with(|tx| tx.borrow().as_ref().expect("no test listener").send(server).unwrap());
    let (mut sender, connection) = http1::handshake(TokioIo::new(client)).await.unwrap();
    tokio::spawn(async move {
        // Cancellation can close the connection before the server responds.
        let _ = connection.await;
    });
    let response = sender.send_request(request).await.unwrap();
    Ok(response.map(reqwest::Body::wrap).into())
}
