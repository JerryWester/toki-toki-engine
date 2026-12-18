#[cfg(not(target_arch = "wasm32"))]
fn main() {
    toki_app::run_native();
}

#[cfg(target_arch = "wasm32")]
fn main() {}
