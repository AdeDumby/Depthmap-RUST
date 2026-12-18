//! Command line entry point: `rustweb [config.toml]`.

use rustweb::config::Config;
use rustweb::server::Server;
use std::path::PathBuf;

fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("config.toml"), PathBuf::from);

    let server = match Config::load(&path)
        .and_then(|config| Server::bind(config).map_err(|e| format!("cannot start server: {e}")))
    {
        Ok(server) => server,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };

    match server.local_addr() {
        Ok(address) => println!("Listening on http://{address}"),
        Err(e) => eprintln!("cannot read local address: {e}"),
    }
    server.run();
}
