// Shadow stack of 256 KiB, overriding the 32 KiB workspace default in
// .cargo/config.toml. vodozemac crypto frames reach about 67 KiB on the deepest
// non-recursive call chain, and serde_json descends up to its depth limit of
// 128 on top of that.
//
// Scoped to the cdylib (the wasm plugin); native `cargo test` builds a test
// harness whose host linker does not understand `-z stack-size`.
fn main() {
    println!("cargo:rustc-link-arg-cdylib=-z");
    println!("cargo:rustc-link-arg-cdylib=stack-size=262144");
}
