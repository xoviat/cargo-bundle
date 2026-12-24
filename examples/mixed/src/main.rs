//! The Rust half of a mixed-language bundle: built with `cargo build`
//! while `cmd/helper/main.go` is built with `go build`, then packaged
//! side by side.

fn main() {
    println!("hello from Rust in a mixed bundle");
}
