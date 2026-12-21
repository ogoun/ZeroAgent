// Stand-in used only by the browser tests. No SQL or shell execution.
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args, ["migrate", "run", "--database-url", "sqlite://data/app.db"]);
    assert!(std::env::var_os("ZA_HOME").is_none());
    assert!(std::env::var_os("DATABASE_URL").is_none());
    std::fs::write("invoked.txt", "once").unwrap();
    println!("private SQLx output");
}
