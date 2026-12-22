//! Stand-in for the Bitwarden CLI in performance tests. Each call waits like a Node.js
//! start (BITTYPERS_FAKE_MS, default 400 ms) and answers with fixed data.
fn main() {
    let delay = std::env::var("BITTYPERS_FAKE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(400);
    std::thread::sleep(std::time::Duration::from_millis(delay));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| !a.starts_with("--"))
        .collect();
    let response = match words.as_slice() {
        ["list", "folders"] => r#"[{"id":"f1","name":"Games"}]"#,
        ["list", "items"] => {
            r#"[{"id":"1","name":"Steam","folderId":"f1","login":{"username":"player@example.test","password":"x","uris":[{"uri":"https://store.steampowered.com"}]}}]"#
        }
        // Without --passwordenv, prompt like the CLI does when the desktop app declines.
        ["unlock"] if !args.iter().any(|a| a == "--passwordenv") => {
            eprint!("? Master password: [input is hidden] ");
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            if line != "p@ss wörd€\n" {
                eprintln!("\nCryptography error, The decryption operation failed");
                std::process::exit(1);
            }
            return print!("{}", "A".repeat(88));
        }
        ["unlock", ..] => return print!("{}", "A".repeat(88)),
        ["sync"] | ["lock"] => return,
        _ => std::process::exit(2),
    };
    print!("{response}");
}
