#![forbid(unsafe_code)]

fn main() {
    let args = hivemind_db::command("hivemind-db")
        .version(env!("CARGO_PKG_VERSION"))
        .get_matches();
    match hivemind_db::execute(&args) {
        Ok(value) if value.is_null() => (),
        Ok(value) if args.subcommand_name() == Some("create") => {
            println!("{}", value["id"].as_str().unwrap())
        }
        Ok(value) => println!("{value}"),
        Err(err) => {
            eprintln!("hivemind-db: {err}");
            std::process::exit(1)
        }
    }
}
