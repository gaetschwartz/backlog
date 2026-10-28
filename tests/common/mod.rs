use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

pub struct Route {
    pub path: String,
    pub status: u16,
    pub body: Vec<u8>,
}

impl Route {
    pub fn ok(path: impl Into<String>, body: impl Into<Vec<u8>>) -> Self {
        Self {
            path: path.into(),
            status: 200,
            body: body.into(),
        }
    }
}

pub struct Server {
    pub base: String,
    _thread: thread::JoinHandle<()>,
}

fn respond(routes: &HashMap<String, (u16, Vec<u8>)>, request: &str) -> Vec<u8> {
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let (status, body) = routes
        .get(path)
        .cloned()
        .unwrap_or((404, b"not found".to_vec()));
    let mut response = format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend(body);
    response
}

pub fn serve(build_routes: impl FnOnce(&str) -> Vec<Route>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let routes: HashMap<String, (u16, Vec<u8>)> = build_routes(&base)
        .into_iter()
        .map(|route| (route.path, (route.status, route.body)))
        .collect();
    let handle = thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0_u8; 4096];
            let Ok(read) = stream.read(&mut buffer) else {
                continue;
            };
            let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
            let _ = stream.write_all(&respond(&routes, &request));
        }
    });
    Server {
        base,
        _thread: handle,
    }
}
