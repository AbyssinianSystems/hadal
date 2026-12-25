#[path = "../app.rs"]
mod app;
#[allow(dead_code)]
#[path = "../messages.rs"]
mod messages;

fn main() {
    app::main()
}
