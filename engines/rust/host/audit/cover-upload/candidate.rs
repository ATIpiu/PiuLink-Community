pub(super) fn replay() {
    let mut args = std::env::args_os().skip(1);
    let root = PathBuf::from(args.next().expect("directory")).join("rust");
    let body = fs::read(args.next().expect("request body")).unwrap();
    let fixture = args.next().expect("download fixture");
    assert!(args.next().is_none());
    fs::create_dir_all(&root).unwrap();
    let data: Value = serde_json::from_slice(&body).unwrap();
    let (status, response) = match write_cover(&root, &data, |path| {
        assert!(path.as_str().starts_with("/igdb/image/upload/t_cover_big_2x/"));
        (fixture != "fail").then(|| fs::read(fixture).unwrap())
    }) {
        Ok(path) => (200, serde_json::json!({
            "status":true,
            "path":format!("covers/{}",path.file_name().unwrap().to_str().unwrap()),
        })),
        Err(error) => (400, serde_json::json!({"status":false,"status_code":400,"error":error.to_string()})),
    };
    println!("{status} {response}");
}
