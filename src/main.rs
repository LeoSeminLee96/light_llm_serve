#![forbid(unsafe_code)]

mod artifact;
mod chat;
mod config;
mod http;
mod pool;

use crate::chat::{Chat, MAX_BODY};
use crate::config::{Config, invalid, parse_hex};
use crate::http::{Wire, error, framing, head, respond, upstream};
use crate::pool::{AcquireError, Pool};
use serde_json::json;
use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

const MAX_CONNECTIONS: usize = 16;
const REQUEST_TIME: Duration = Duration::from_secs(10);
const INFERENCE_TIME: Duration = Duration::from_secs(180);
const CHAT: &str = "/v1/chat/completions";

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some("--help".as_ref()) {
        println!("Usage: light-llm-serve [--check] [serve.json]");
        return Ok(());
    }
    let check = first.as_deref() == Some("--check".as_ref());
    let path = if check { args.next() } else { first }.unwrap_or_else(|| "serve.json".into());
    if args.next().is_some() {
        return Err(invalid("Usage: light-llm-serve [--check] [serve.json]"));
    }
    let config = Config::load(Path::new(&path))?;
    if check {
        let _bundle = artifact::verify_bundle(&config)?;
        for model in &config.models {
            let footprint = artifact::model_footprint(&config, model)?;
            let (_files, template) = artifact::verify_model(&config.models_dir, model, footprint)?;
            println!("Verified {} ({})", model.id, template.name());
        }
        return Ok(());
    }
    let secret = std::env::var("LIGHT_LLM_API_KEY")
        .ok()
        .as_deref()
        .and_then(parse_hex)
        .ok_or_else(|| {
            invalid("Set LIGHT_LLM_API_KEY to 32 random bytes encoded as lowercase hex")
        })?;
    let pool = Pool::new(config, secret)?;
    let address = (Ipv4Addr::LOCALHOST, pool.config.port);
    let listener = TcpListener::bind(address)?;
    eprintln!("Listening on http://{}:{}/v1", address.0, address.1);

    let connections = AtomicUsize::new(0);
    thread::scope(|scope| {
        let result = accept(&listener, &pool, &secret, &connections, scope);
        pool.request_shutdown();
        drop(listener);
        pool.stop_workers();
        result
    })
}

fn accept<'scope>(
    listener: &TcpListener,
    pool: &'scope Pool,
    secret: &'scope [u8; 32],
    connections: &'scope AtomicUsize,
    scope: &'scope thread::Scope<'scope, '_>,
) -> io::Result<()> {
    while !pool.is_stopping() {
        let (client, _) = listener.accept()?;
        if pool.is_stopping() {
            break;
        }
        if connections
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < MAX_CONNECTIONS).then_some(n + 1)
            })
            .is_err()
        {
            continue;
        }
        let limit = Connection(connections);
        thread::Builder::new()
            .name("llm-client".into())
            .stack_size(512 * 1024)
            .spawn_scoped(scope, move || {
                let _limit = limit;
                let _ = serve(client, pool, secret);
            })?;
    }
    Ok(())
}

struct Connection<'a>(&'a AtomicUsize);

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn serve(client: TcpStream, pool: &Pool, secret: &[u8; 32]) -> io::Result<()> {
    let mut reader = BufReader::new(Wire::new(client, REQUEST_TIME)?);
    let request = match head(&mut reader) {
        Ok(head) => head,
        Err(_) => return error(reader.get_mut(), 400, "Malformed HTTP request"),
    };
    let wire = reader.get_mut();
    let Some((method, path)) = request
        .first
        .strip_suffix(" HTTP/1.1")
        .and_then(|line| line.split_once(' '))
    else {
        return error(wire, 400, "Expected an HTTP/1.1 request");
    };
    let port = pool.config.port;
    let port_text = port.to_string();
    if !matches!(
        request.field("host").and_then(|host| host.split_once(':')),
        Some(("127.0.0.1" | "localhost" | "host.docker.internal", host_port)) if host_port == port_text
    ) {
        return error(wire, 403, "Use the local server address");
    }
    if request.field("origin").is_some() {
        return error(wire, 403, "Browser origins are disabled");
    }
    if !authorized(request.field("authorization"), secret) {
        return error(wire, 401, "Invalid API key");
    }
    if ["transfer-encoding", "content-encoding", "upgrade"]
        .iter()
        .any(|field| request.field(field).is_some())
    {
        return error(wire, 400, "Unsupported request headers");
    }
    let Ok(length) = request.length() else {
        return error(wire, 400, "Invalid Content-Length");
    };
    let expect = request.field("expect");
    if expect.is_some_and(|value| !value.eq_ignore_ascii_case("100-continue")) {
        return error(wire, 417, "Unsupported HTTP expectation");
    }
    match (method, path) {
        ("POST", "/shutdown") => {
            if length.unwrap_or(0) != 0 {
                return error(wire, 400, "Shutdown requests cannot include a body");
            }
            pool.request_shutdown();
            let address = (Ipv4Addr::LOCALHOST, port).into();
            let _ = TcpStream::connect_timeout(&address, Duration::from_millis(250));
            respond(wire, 200, br#"{"status":"stopping"}"#)
        }
        ("GET", "/health" | "/v1/models") => {
            if length.unwrap_or(0) != 0 {
                return error(wire, 400, "GET requests cannot include a body");
            }
            let body = if path == "/health" {
                json!({"status":"ok"})
            } else {
                let data: Vec<_> = pool.config.models.iter()
                    .map(|model| json!({"id": model.id, "object":"model", "created":0, "owned_by":"local"}))
                    .collect();
                json!({"object":"list","data":data})
            };
            respond(wire, 200, &serde_json::to_vec(&body)?)
        }
        ("POST", CHAT) => {
            let Some(length) = length.filter(|&n| n != 0) else {
                return error(wire, 400, "A JSON body with Content-Length is required");
            };
            if length > MAX_BODY {
                return error(wire, 413, "Request body exceeds 3 MiB");
            }
            if !request.field("content-type").is_some_and(|kind| {
                kind.split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
            }) {
                return error(wire, 415, "Expected application/json");
            }
            if expect.is_some() {
                wire.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
            }
            let mut body = vec![0; length];
            if reader.read_exact(&mut body).is_err() {
                return error(reader.get_mut(), 400, "Incomplete request body");
            }
            let chat = Chat::parse(&body);
            drop(body);
            let wire = reader.get_mut();
            match chat {
                Ok(chat) => execute(wire, pool, chat),
                Err(err) if err.is_data() => error(wire, 400, "Invalid or unsupported chat fields"),
                Err(_) => error(wire, 400, "Malformed chat JSON. Send UTF-8 JSON"),
            }
        }
        _ => error(wire, 404, "Unknown endpoint"),
    }
}

fn authorized(header: Option<&str>, expected: &[u8; 32]) -> bool {
    let Some(key) = header
        .and_then(|auth| auth.strip_prefix("Bearer "))
        .and_then(parse_hex)
    else {
        return false;
    };
    key.iter()
        .zip(expected)
        .fold(0_u8, |diff, (a, b)| std::hint::black_box(diff | (a ^ b)))
        == 0
}

fn execute(client: &mut Wire, pool: &Pool, mut chat: Chat) -> io::Result<()> {
    let Some(index) = pool
        .config
        .models
        .iter()
        .position(|model| model.id == chat.model)
    else {
        return error(client, 404, "Unknown model");
    };
    let model = &pool.config.models[index];
    if let Err(message) = chat.prepare(model) {
        return error(client, 400, message);
    }
    let mut lease = match pool.acquire(index) {
        Ok(lease) => lease,
        Err(AcquireError::Busy) => {
            client.deadline(Duration::from_secs(5));
            return error(client, 429, "Model or memory budget is busy");
        }
        Err(AcquireError::Start) => {
            client.deadline(Duration::from_secs(5));
            return error(client, 503, "Model could not be loaded");
        }
    };
    let body = serde_json::to_vec(&chat)?;
    client.deadline(INFERENCE_TIME);
    let Ok((mut reader, response)) =
        upstream(lease.port, &lease.token, CHAT, Some(&body), INFERENCE_TIME)
    else {
        return error(client, 502, "Inference worker is unavailable");
    };
    let Ok(status) = response.status() else {
        return error(client, 502, "Invalid inference response");
    };
    if status == 400 {
        let result = error(
            client,
            400,
            "Model rejected the request or its context was exceeded",
        );
        lease.finish();
        return result;
    }
    let mime = if chat.streaming() {
        "text/event-stream"
    } else {
        "application/json"
    };
    if status != 200
        || response.field("content-encoding").is_some()
        || !response
            .field("content-type")
            .is_some_and(|kind| kind.split(';').next() == Some(mime))
    {
        return error(client, 502, "Invalid inference response");
    }
    let Ok(frame) = framing(&response) else {
        return error(client, 502, "Invalid inference response framing");
    };
    if chat.streaming() {
        client.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
        frame.copy(&mut reader, client)?;
    } else {
        let mut json = Vec::new();
        if frame.copy(&mut reader, &mut json).is_err()
            || serde_json::from_slice::<serde::de::IgnoredAny>(&json).is_err()
        {
            return error(client, 502, "Malformed inference response");
        }
        respond(client, 200, &json)?;
    }
    lease.finish();
    Ok(())
}
