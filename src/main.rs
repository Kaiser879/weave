mod actions;
mod client;
mod config;
mod events;
mod graphics;
mod history;
mod image_output;
mod ipc;
mod layout;
#[cfg(test)]
mod layout_tests;
mod model;
mod motion;
mod probe;
mod prototype;
mod render;
mod runtime;
mod server;
mod session;
mod text;
mod ui;
mod wire;

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("weave: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] | ["--help"] | ["-h"] => {
            println!(
                "Weave / scrolling terminal multiplexer\n\n\
                 Usage: weave new --attach NAME\n\
                 weave attach [--takeover] NAME\n\
                 weave help\n\
                 weave backend-probe [--editor]\n\
                        weave prototype [OPTIONS]\n\n\
                 backend-probe checks real PTYs. --editor requires Neovim.\n\
                 prototype is an interactive layout fixture, not a live multiplexer.\n\
                 Run weave prototype --help for controls and snapshot options.\n\
                 Sessions: new [--attach] NAME, attach [--takeover] NAME, list, end NAME\n\
                 Management: workspace, window, column, view; use weave help."
            );
            Ok(())
        }
        ["--version"] => {
            println!("weave {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["backend-probe"] => probe::run(false),
        ["backend-probe", "--editor"] => probe::run(true),
        ["prototype", ..] => prototype::run(&args[1..]),
        _ => client::cli(&args),
    }
}
