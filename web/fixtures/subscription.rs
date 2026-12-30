//! Offline stand-ins for the two CLI processes, used only in the isolated Playwright profile.
use std::{
    env, fs,
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
};
fn main() {
    let dir = PathBuf::from(env::var_os("CODEX_HOME").unwrap());
    assert_eq!(dir, env::current_dir().unwrap());
    let proxy = env::var("HTTPS_PROXY").unwrap();
    assert_eq!(proxy, env::var("HTTP_PROXY").unwrap());
    assert!(proxy.ends_with("@example.invalid:9080"));
    match env::args().nth(1).unwrap().as_str() {
        "login" => {
            assert!(dir.ends_with("chatgpt"));
            let access = ["test", "session"].join("-");
            fs::write(dir.join("auth.json"),format!(r#"{{"auth_mode":"chatgpt","tokens":{{"access_token":"{access}","account_id":"test"}}}}"#)).unwrap();
        }
        "proxy" => {
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            let state = dir.join(".zeroaimemory/proxy");
            fs::create_dir_all(&state).unwrap();
            fs::write(state.join("key"), "ab".repeat(16)).unwrap();
            let port = server.local_addr().unwrap().port();
            fs::write(state.join("temp"), format!(r#"{{"port":{port}}}"#)).unwrap();
            fs::rename(state.join("temp"), state.join("run.json")).unwrap();
            let (mut client, _) = server.accept().unwrap();
            let mut data = [0; 8192];
            let count = client.read(&mut data).unwrap();
            assert!(String::from_utf8_lossy(&data[..count]).contains("/models?"));
            let body = r#"{"models":[{"slug":"fixture-hide","visibility":"hide"},{"slug":"sample-model"}]}"#;
            write!(client,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
        _ => panic!(),
    }
}
