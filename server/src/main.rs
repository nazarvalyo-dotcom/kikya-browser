//! `kikya-sync-server`. Settings come from the environment:
//! `KIKYA_LISTEN` (default 127.0.0.1:8787), `KIKYA_DB` (default kikya-sync.db),
//! `KIKYA_REGISTRATION=closed` to stop new accounts.

fn main() {
    let var = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
    let listen = var("KIKYA_LISTEN", "127.0.0.1:8787");
    let database = var("KIKYA_DB", "kikya-sync.db");
    let open = var("KIKYA_REGISTRATION", "open") != "closed";
    let app = match kikya_sync_server::App::open(database.as_ref(), open) {
        Ok(app) => app,
        Err(e) => {
            eprintln!("Cannot open {database}: {e}");
            std::process::exit(1);
        }
    };
    let server = match tiny_http::Server::http(&listen) {
        Ok(server) => server,
        Err(e) => {
            eprintln!("Cannot listen on {listen}: {e}");
            std::process::exit(1);
        }
    };
    println!("Kikya sync server on {listen}, database {database}");
    println!("Plain HTTP: publish it only behind a TLS reverse proxy.");
    kikya_sync_server::serve(app, server);
}
