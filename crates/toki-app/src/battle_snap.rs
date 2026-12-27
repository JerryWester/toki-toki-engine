#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    toki_app::snapshot::run(std::env::args().skip(1))
}

#[cfg(target_arch = "wasm32")]
fn main() {}
