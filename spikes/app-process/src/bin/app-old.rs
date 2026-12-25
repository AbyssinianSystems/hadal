#[path = "../app.rs"]
mod app;
#[allow(dead_code)]
#[path = "../messages_old.rs"]
mod messages;

fn main() {
    app::main()
}
