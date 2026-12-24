//! A local server that answers with prepared responses, for the tests of
//! the providers.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use crate::http::{Client, Connection};

/// A request the server got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// Path and query, as sent (still percent-encoded).
    pub target: String,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The body as JSON; `Null` when it is none.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_default()
    }
}

#[derive(Debug)]
struct Route {
    method: &'static str,
    target: String,
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: String,
}

#[derive(Debug, Default)]
struct State {
    routes: Vec<Route>,
    requests: Vec<Request>,
}

/// Answers on `127.0.0.1` until the test process ends. A request without a
/// route gets 501, so a wrong path never looks like "not found".
#[derive(Debug)]
pub struct FakeServer {
    address: String,
    state: Arc<Mutex<State>>,
}

impl FakeServer {
    /// # Panics
    ///
    /// When no local port can be opened.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free local port");
        let address = listener.local_addr().expect("a bound address").to_string();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                // A client that hangs up early is its test's business.
                let _ = answer(stream, &shared);
            }
        });
        Self { address, state }
    }

    /// `127.0.0.1:1234`.
    pub fn host(&self) -> &str {
        &self.address
    }

    /// A connection to it with the token `tok`.
    ///
    /// # Panics
    ///
    /// When the HTTP client cannot be built.
    pub fn connection(&self) -> Connection {
        Connection {
            client: Client::new("gf-test").expect("an HTTP client"),
            protocol: "http".into(),
            host: self.address.clone(),
            token: "tok".into(),
        }
    }

    /// Answers `method` on `target` (path and query, as sent) with JSON.
    /// Several routes for one target are used in turn, the last one kept.
    pub fn on(&self, method: &'static str, target: &str, status: u16, body: impl ToString) {
        self.on_with(method, target, status, Vec::new(), body);
    }

    /// As [`on`](Self::on), with more headers.
    pub fn on_with(
        &self,
        method: &'static str,
        target: &str,
        status: u16,
        headers: Vec<(&'static str, String)>,
        body: impl ToString,
    ) {
        self.lock().routes.push(Route {
            method,
            target: target.to_owned(),
            status,
            headers,
            body: body.to_string(),
        });
    }

    /// Every request so far, in order.
    pub fn requests(&self) -> Vec<Request> {
        self.lock().requests.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("no test panics holding it")
    }
}

fn answer(stream: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut words = line.split_whitespace().map(str::to_owned);
    let (Some(method), Some(target)) = (words.next(), words.next()) else {
        return Ok(());
    };
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;

    let response = {
        let mut state = state.lock().expect("no test panics holding it");
        let matching: Vec<usize> = state
            .routes
            .iter()
            .enumerate()
            .filter(|(_, r)| r.method == method && r.target == target)
            .map(|(i, _)| i)
            .collect();
        let response = match matching.as_slice() {
            [] => render(
                501,
                &[],
                &format!("{{\"message\":\"no route: {method} {target}\"}}"),
            ),
            [only] => {
                let route = &state.routes[*only];
                render(route.status, &route.headers, &route.body)
            }
            [first, ..] => {
                let route = state.routes.remove(*first);
                render(route.status, &route.headers, &route.body)
            }
        };
        state.requests.push(Request {
            method,
            target,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        });
        response
    };
    reader.get_mut().write_all(response.as_bytes())
}

fn render(status: u16, headers: &[(&'static str, String)], body: &str) -> String {
    let mut out = format!(
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(body);
    out
}
