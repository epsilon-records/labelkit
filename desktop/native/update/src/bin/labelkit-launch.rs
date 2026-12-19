#[cfg(any(windows, target_os = "linux"))]
fn main() -> Result<(), labelkit_verify::Error> {
    labelkit_verify::portable::launch()
}
#[cfg(target_os = "macos")]
fn main() {}
