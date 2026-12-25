use app_process::{bench, formats, session, window};

const USAGE: &str = "usage: app-process bench [--rounds N] [--moves N] [--load] [--no-draw]
       app-process formats
       app-process window [--shots DIR]";

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let flag = |name: &str| args.iter().any(|a| a == name);
    let number = |name, default| value(name).map_or(default, |v| v.parse().expect(USAGE));
    session::write_manifests();
    let good = match args.first().map(String::as_str) {
        Some("bench") => {
            bench::run(number("--rounds", 5), number("--moves", 120), flag("--load"), !flag("--no-draw"));
            true
        }
        Some("formats") => formats::run(),
        Some("window") => window::run(value("--shots").map(Into::into)),
        _ => {
            eprintln!("{USAGE}");
            return std::process::ExitCode::from(2);
        }
    };
    let _ = std::fs::remove_dir_all(session::folder(std::process::id()));
    std::process::ExitCode::from(u8::from(!good))
}
