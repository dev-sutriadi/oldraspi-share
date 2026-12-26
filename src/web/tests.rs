use super::*;

fn folder(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rshare-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("share/sub")).unwrap();
    fs::write(d.join("share/halo dunia.txt"), "0123456789").unwrap();
    fs::write(d.join("share/.rahasia"), "x").unwrap();
    fs::write(d.join("luar.txt"), "secret").unwrap();
    std::os::unix::fs::symlink(d.join("luar.txt"), d.join("share/pintas")).unwrap();
    d
}

fn ask(port: u16, head: &str, body: &[u8]) -> String {
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.write_all(format!("{head}\r\n\r\n").as_bytes()).unwrap();
    c.write_all(body).unwrap();
    let mut out = Vec::new();
    let _ = c.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

fn cookie(server: &Server) -> String {
    let reply = ask(server.port, &format!("GET /?pin={} HTTP/1.1", server.pin()), b"");
    let c = reply.split("Set-Cookie: ").nth(1).expect("signed in").split(';').next().unwrap();
    format!("Cookie: {c}")
}

#[test]
fn nothing_outside_the_folder() {
    let d = folder("paths");
    let root = d.join("share");
    assert!(inside(&root, "halo dunia.txt").is_some());
    for bad in ["../luar.txt", "sub/../../luar.txt", ".rahasia", "pintas", "/etc/passwd", "a\0b"] {
        assert!(inside(&root, bad).is_none(), "{bad}");
    }
    assert_eq!(free_name(&root, "halo dunia.txt"), root.join("halo dunia (2).txt"));
    assert_eq!(range(Some("bytes=3-"), 10), Some((3, 9)));
    assert_eq!(range(Some("bytes=10-"), 10), None);
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn pin_download_and_upload() {
    let d = folder("http");
    let root = d.join("share");
    let server = Server::start(&root, 0).unwrap();
    let port = server.port;
    for head in ["GET /f/halo%20dunia.txt HTTP/1.1", "PUT /u/a HTTP/1.1\r\nContent-Length: 1"] {
        assert!(ask(port, head, b"").starts_with("HTTP/1.1 403"), "{head}");
    }
    let c = cookie(&server);
    let list = ask(port, &format!("GET / HTTP/1.1\r\n{c}"), b"");
    assert!(list.contains("halo%20dunia.txt") && !list.contains(".rahasia") && !list.contains("pintas"));
    assert!(ask(port, &format!("GET /f/halo%20dunia.txt HTTP/1.1\r\n{c}"), b"").ends_with("\r\n\r\n0123456789"));
    assert!(
        ask(port, &format!("GET /f/halo%20dunia.txt HTTP/1.1\r\n{c}\r\nRange: bytes=7-"), b"").ends_with("\r\n\r\n789")
    );
    assert!(ask(port, &format!("GET /f/..%2Fluar.txt HTTP/1.1\r\n{c}"), b"").starts_with("HTTP/1.1 404"));
    let put = |path: &str, body: &[u8]| {
        ask(port, &format!("PUT {path} HTTP/1.1\r\n{c}\r\nContent-Length: {}", body.len()), body)
    };
    assert!(put("/u/halo%20dunia.txt", b"baru").starts_with("HTTP/1.1 201"));
    assert_eq!(fs::read(root.join("halo dunia.txt")).unwrap(), b"0123456789", "never overwritten");
    assert_eq!(fs::read(root.join("halo dunia (2).txt")).unwrap(), b"baru");
    assert!(put("/u/sub/foto.jpg", b"jpg").starts_with("HTTP/1.1 201"));
    for bad in ["/u/..%2Fx", "/u/.profile", "/u/nope/x", "/u/pintas%2Fx"] {
        assert!(put(bad, b"x").starts_with("HTTP/1.1 400"), "{bad}");
    }
    assert!(!d.join("x").exists() && !root.join(".profile").exists());
    drop(server);
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn guessing_locks_the_door() {
    let d = folder("guess");
    let server = Server::start(&d.join("share"), 0).unwrap();
    let wrong = if server.pin() == "000000" { "000001" } else { "000000" };
    for _ in 0..TRIES {
        assert!(ask(server.port, &format!("GET /?pin={wrong} HTTP/1.1"), b"").starts_with("HTTP/1.1 403"));
    }
    let reply = ask(server.port, &format!("GET /?pin={} HTTP/1.1", server.pin()), b"");
    assert!(reply.starts_with("HTTP/1.1 429"), "even the right PIN waits");
    drop(server);
    fs::remove_dir_all(d).unwrap();
}
