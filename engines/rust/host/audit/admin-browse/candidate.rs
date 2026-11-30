mod admin_browse;

fn main() {
    let mut args = std::env::args().skip(1);
    std::env::set_current_dir(args.next().expect("fixture directory")).unwrap();
    let query = args.next().expect("query");
    assert!(args.next().is_none());
    let (status, body) = admin_browse::response(&query);
    println!("{status} {body}");
}
