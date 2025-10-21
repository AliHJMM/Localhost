mod config;
mod handlers;
mod http;
mod server;

#[cfg(unix)]
use server::Server;

use config::settings::{parse_from_file};


#[cfg(unix)]
fn main() {
    let loaded = match parse_from_file("localhost.conf") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("Config error: {e}");
            std::process::exit(1);
        }
    };

    let mut server = Server::new(&loaded.listen_csv, loaded.routes);
    server.set_upload_limit(loaded.max_upload);
    server.configure_cgi_mappings(loaded.cgi_ext);
    server.register_vhosts(loaded.vhosts);

    println!("Server running on http://{}", loaded.listen_csv);
    server.start_event_loop();
}
#[cfg(not(unix))]
fn main() {
    compile_error!(
        "This project targets Linux/WSL2 with epoll. Build/run on a UNIX target like WSL2/Ubuntu"
    );
}
