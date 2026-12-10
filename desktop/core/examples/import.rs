//! Import ERN files into a catalogue file from the command line, for testing and seeding:
//! `cargo run -p labelkit-core --example import -- catalogue.db release.xml [more.xml…]`

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(db) = args.next() else {
        eprintln!("usage: import <catalogue.db> <ern.xml>…");
        std::process::exit(2);
    };
    let docs: Vec<(String, String)> = args
        .map(|p| (p.clone(), std::fs::read_to_string(&p).expect("read file")))
        .collect();
    let cat = labelkit_core::Catalogue::open(std::path::Path::new(&db), "command line")
        .expect("open catalogue");
    let plan = labelkit_core::ern_import::parse(&docs);
    for issue in &plan.issues {
        println!("{}: {}", issue.level, issue.message);
    }
    match labelkit_core::ern_import::apply(&cat, &plan) {
        Ok(s) => println!("{s:?}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
