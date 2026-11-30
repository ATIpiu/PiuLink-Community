use serde_json::json;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mut profile = json!({"root":{"uniqueid":"paired-root"}});
    let initial = password::verifier("qa", "prior:pass", "Old%FixtureSaltA");
    password::apply(&mut profile, &initial);
    let result = password::require_json((args[0] != "none").then_some(&args[0])).and_then(|()| {
        let change = password::Change::parse(args[1].as_bytes())?;
        let (username, password) = change.replacement(&profile)?;
        let replacement = password::verifier(username, password, "New%FixtureSaltA");
        password::apply(&mut profile, &replacement);
        Ok(())
    });
    match result {
        Ok(()) => {
            println!("accepted");
            for field in password::FIELDS {
                println!("{}", profile[field].as_str().unwrap());
            }
        }
        Err(error) => println!("{error}"),
    }
    println!("{}", profile["root"]["uniqueid"].as_str().unwrap());
}
