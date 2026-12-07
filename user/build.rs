// Rebuild the programs when the linker script changes (Cargo doesn't know
// the linker reads it).
fn main() {
    println!("cargo:rerun-if-changed=user.ld");
}
