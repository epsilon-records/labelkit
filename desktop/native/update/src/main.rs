use std::io::Read;
fn main() -> Result<(), labelkit_verify::Error> {
    let mut args = std::env::args_os().skip(1);
    let mut data = Vec::new();
    std::fs::File::open(args.next().ok_or("Missing archive")?)?
        .take(labelkit_verify::LIMIT + 1)
        .read_to_end(&mut data)?;
    let encoded = std::fs::read_to_string(args.next().ok_or("Missing base64 signature file")?)?;
    labelkit_verify::verify(&data, &encoded)?;
    println!("Verified archive signature");
    Ok(())
}
