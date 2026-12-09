//! Console build: for development, `--bench`, `--install`. Logs go to the terminal too.

fn main() {
    std::process::exit(deck_agent::run());
}
