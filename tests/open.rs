//! WO-P7 acceptance: `workflowlive open` resolves the enabled project, makes sure a WorkFlow Live
//! collector serves it, prints its link and never opens a browser.

mod common;
use common::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

struct Env {
    root: PathBuf,
    data: PathBuf,
    port: u16,
}
impl Drop for Env {
    fn drop(&mut self) {
        for pid in collectors(&self.data) {
            let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn setup(tag: &str) -> Env {
    let root = std::env::temp_dir().join(format!("wfl-open-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    Env { data: root.join("data"), root, port: free_port() }
}

/// Run `workflowlive [args]` in `cwd`.
fn wfl(env: &Env, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_workflowlive"))
        .args(args)
        .current_dir(cwd)
        .env("WFL_DATA_DIR", &env.data)
        .env("WFL_PORT", env.port.to_string())
        .env("WFL_TICK_MS", "200") // inherited by a collector `open` starts: quick registry reloads
        .output()
        .unwrap()
}
fn text(o: &Output) -> (String, String) {
    (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

#[test]
fn open_starts_the_collector_once_and_prints_the_project_link() {
    let env = setup("main");
    let proj = project(&env.root, "one");
    let (e, _) = workflowlive::registry::register(&env.data, &proj, 1).unwrap();
    std::fs::create_dir_all(proj.join("backlog/BASELINE/sub")).unwrap();

    let o = wfl(&env, &proj.join("backlog/BASELINE/sub"), &["open"]); // from a subdirectory
    let (out, err) = text(&o);
    assert!(o.status.success(), "{out}{err}");
    let url = format!("http://127.0.0.1:{}/p/{}", env.port, e.id);
    assert_eq!(out.lines().last(), Some(url.as_str()), "{out}");
    assert_eq!(collectors(&env.data).len(), 1, "collector started");
    assert_eq!(http(env.port, "GET", &format!("/p/{}", e.id), &[], "").0, 200, "the link works");

    // Again, and bare `workflowlive` inside the project: same link, no second collector.
    let attempts = workflowlive::launch::start_attempts(&env.data);
    for args in [&["open"][..], &[][..]] {
        let o = wfl(&env, &proj, args);
        assert!(o.status.success());
        assert_eq!(text(&o).0.lines().last(), Some(url.as_str()));
    }
    assert_eq!(workflowlive::launch::start_attempts(&env.data), attempts, "no new start attempt");
    assert_eq!(collectors(&env.data).len(), 1);

    // A project registered while the collector runs: `open` waits for the next rescan.
    let two = project(&env.root, "two");
    let (e2, _) = workflowlive::registry::register(&env.data, &two, 1).unwrap();
    let o = wfl(&env, &two, &["open"]);
    assert!(o.status.success(), "{:?}", text(&o));
    assert_eq!(text(&o).0.lines().last(), Some(format!("http://127.0.0.1:{}/p/{}", env.port, e2.id).as_str()));
    assert_eq!(collectors(&env.data).len(), 1);
}

#[test]
fn unregistered_directory_changes_nothing_and_explains() {
    let env = setup("unreg");
    let proj = project(&env.root, "one");
    let o = wfl(&env, &proj, &["open"]);
    let (out, err) = text(&o);
    assert_eq!(o.status.code(), Some(1));
    assert!(out.is_empty() && err.contains("not enabled") && err.contains("wfl-hook install-claude"), "{err}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(collectors(&env.data).is_empty(), "no collector started");
    assert!(!env.data.join("projects.json").exists(), "nothing registered");
    // Bare `workflowlive` outside an enabled project still means `serve` (not tested further here).
}

#[test]
fn a_foreign_service_on_the_port_is_reported_not_used() {
    let mut env = setup("foreign");
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    env.port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let _ = std::io::Write::write_all(&mut c, b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi");
        }
    });
    let proj = project(&env.root, "one");
    workflowlive::registry::register(&env.data, &proj, 1).unwrap();
    let o = wfl(&env, &proj, &["open"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).1.contains("used by another program"), "{:?}", text(&o));
    assert_eq!(workflowlive::launch::start_attempts(&env.data), 0);
}
