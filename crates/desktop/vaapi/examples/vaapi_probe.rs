//! Prints what VA-API offers on this machine for H.264 ConstrainedBaseline.
//!
//! `cargo run -p vaapi --example vaapi_probe` (Linux with an Intel or AMD GPU; elsewhere it
//! reports "unavailable").
fn main() {
    let p = vaapi::probe();
    println!("encode: {}", p.encode);
    println!("decode: {}", p.decode);
    println!("driver: {}", p.driver.as_deref().unwrap_or("none"));
    match &p.device {
        Some(d) => println!("device: {}", d.display()),
        None => println!("device: none"),
    }
}
