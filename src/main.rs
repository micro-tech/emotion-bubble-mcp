use emotion_bubble_mcp::config::Config;
use emotion_bubble_mcp::mcp::Server;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path: Option<PathBuf> = None;
    let mut print_state = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                i += 1;
                match args.get(i) {
                    Some(p) => config_path = Some(PathBuf::from(p)),
                    None => {
                        eprintln!("--config needs a path");
                        std::process::exit(2);
                    }
                }
            }
            "state" => print_state = true,
            "--help" | "-h" => {
                println!(
                    "emotion-bubble-mcp {}\n\nUsage: emotion-bubble-mcp [--config <path>] [state]\n\n\
                     Serves MCP over stdio (tools: emotion_observe, emotion_state,\n\
                     emotion_reset, emotion_event). With no --config, uses\n\
                     ./emotion-bubble.toml if present, else built-in defaults.\n\
                     The `state` subcommand prints the current bubble as JSON and exits.",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            other => {
                eprintln!("unknown arg: {other} (try --help)");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    let default_config = PathBuf::from("emotion-bubble.toml");
    let path = config_path.or_else(|| default_config.exists().then_some(default_config));
    let cfg = match Config::load(path.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("emotion-bubble-mcp: {e}");
            std::process::exit(1);
        }
    };

    let mut server = Server::new(cfg);
    if print_state {
        println!("{}", server.state_report());
        return;
    }
    if let Err(e) = server.serve_stdio() {
        eprintln!("emotion-bubble-mcp: {e}");
        std::process::exit(1);
    }
}
