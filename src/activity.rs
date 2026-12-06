//! Observed-activity classification (WO-P14): one tool call → one fixed `Category`.
//!
//! Deterministic, with a fixed vocabulary: the tool name, or for shell commands the program
//! and its first subcommand. Nothing is inferred beyond that. A command whose parts disagree,
//! or that matches nothing, is `Other`. The command text is only borrowed here; callers keep
//! nothing but the returned category.

use crate::event::Category;

/// Classify one tool call. `command` is the shell command for shell tools.
pub fn classify(tool: &str, command: Option<&str>) -> Category {
    match tool.to_ascii_lowercase().as_str() {
        "read" | "grep" | "glob" | "ls" | "view_image" => Category::Explore,
        "edit" | "write" | "multiedit" | "notebookedit" | "apply_patch" => Category::Implement,
        "bash" | "exec_command" | "shell" | "local_shell" | "unified_exec" => command.map_or(Category::Other, classify_command),
        _ => Category::Other,
    }
}

/// Classify a shell command line.
pub fn classify_command(cmd: &str) -> Category {
    classify_depth(cmd, 0)
}

fn classify_depth(cmd: &str, depth: u8) -> Category {
    let mut found: Vec<Category> = Vec::new();
    for (piped, seg) in segments(&without_heredoc_bodies(cmd)) {
        match segment(&seg, depth) {
            Seg::Neutral => {}
            // Downstream filters (`| tail -20`, `| grep x`) don't change what the pipeline does.
            Seg::Is(Category::Explore) if piped => {}
            Seg::Is(c) => found.push(c),
        }
    }
    found.dedup();
    match found.as_slice() {
        [] => Category::Other,
        [c] => *c,
        _ if found.iter().all(|c| matches!(c, Category::Build | Category::Test)) => Category::Test, // tests build first
        _ if found.iter().all(|c| *c == found[0]) => found[0],
        _ => Category::Other,
    }
}

/// Drop heredoc bodies (`<<EOF` … `EOF`): they are data, not commands.
fn without_heredoc_bodies(cmd: &str) -> String {
    let mut out = String::with_capacity(cmd.len());
    let mut until: Option<String> = None;
    for line in cmd.lines() {
        if let Some(end) = &until {
            if line.trim() == end {
                until = None;
            }
            continue;
        }
        if let Some(pos) = line.find("<<") {
            let rest = line[pos + 2..].trim_start_matches(['-', '<']).trim_start();
            let delim: String = rest.trim_start_matches(['\'', '"']).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if !delim.is_empty() && !line[pos..].starts_with("<<<") {
                until = Some(delim);
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Split on `&&`, `||`, `;`, `|` and newlines outside quotes. Each part says whether it is
/// fed by a pipe.
fn segments(cmd: &str) -> Vec<(bool, Vec<String>)> {
    let mut out = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut piped = false;
    let mut chars = cmd.chars().peekable();
    let flush_word = |word: &mut String, words: &mut Vec<String>| {
        if !word.is_empty() {
            words.push(std::mem::take(word));
        }
    };
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            ' ' | '\t' => flush_word(&mut word, &mut words),
            ';' | '\n' | '&' | '|' => {
                // `2>&1` and `&>` are redirects, not separators.
                if c == '&' && (word.ends_with('>') || chars.peek() == Some(&'>')) {
                    word.push(c);
                    continue;
                }
                // A single `&` (background) also separates.
                let double = chars.peek() == Some(&c);
                if double {
                    chars.next();
                }
                flush_word(&mut word, &mut words);
                if !words.is_empty() {
                    out.push((piped, std::mem::take(&mut words)));
                }
                piped = c == '|' && !double;
            }
            _ => word.push(c),
        }
    }
    flush_word(&mut word, &mut words);
    if !words.is_empty() {
        out.push((piped, words));
    }
    out
}

enum Seg {
    Neutral,
    Is(Category),
}

/// True for an output redirect into a file (not `2>&1`, not `/dev/null`).
fn writes_file(words: &[String]) -> bool {
    words.iter().enumerate().any(|(i, w)| {
        let Some(pos) = w.find('>') else { return false };
        let target = &w[pos..].trim_start_matches('>');
        let target = if target.is_empty() { words.get(i + 1).map(String::as_str).unwrap_or("") } else { target };
        !(target.starts_with('&') || target == "/dev/null" || target.is_empty())
    })
}

fn segment(words: &[String], depth: u8) -> Seg {
    // Skip `VAR=x`, and wrappers that don't change what runs.
    let mut i = 0;
    while let Some(w) = words.get(i) {
        let is_assign = w.contains('=') && !w.starts_with('-') && w.split('=').next().is_some_and(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        match w.as_str() {
            _ if is_assign => i += 1,
            "sudo" | "env" | "time" | "nice" | "command" | "exec" => i += 1,
            "timeout" => i += 2,
            _ => break,
        }
    }
    let Some(prog) = words.get(i) else { return Seg::Neutral };
    let prog = prog.rsplit('/').next().unwrap_or(prog);
    let args = &words[i + 1..];
    let sub = args.iter().find(|a| !a.starts_with('-')).map(String::as_str).unwrap_or("");
    let has = |flag: &str| args.iter().any(|a| a == flag || (flag.len() == 2 && a.starts_with('-') && !a.starts_with("--") && a.contains(&flag[1..])));
    use Category::*;
    let c = match prog {
        "cd" | "pushd" | "popd" | "echo" | "printf" | "true" | ":" | "set" | "export" | "sleep" | "source" | "." | "clear" | "date" => {
            return if writes_file(words) { Seg::Is(Implement) } else { Seg::Neutral };
        }
        "bash" | "sh" | "zsh" if depth == 0 => {
            // `bash -lc '<cmd>'` (how Codex often runs commands): classify the inner command.
            return match args.iter().position(|a| a.starts_with('-') && a.contains('c')) {
                Some(p) => args.get(p + 1).map_or(Seg::Is(Other), |inner| Seg::Is(classify_depth(inner, 1))),
                None => Seg::Is(Other),
            };
        }
        _ if writes_file(words) => Implement,
        "git" | "gh" => Git,
        "apply_patch" | "tee" | "mkdir" | "touch" | "cp" | "mv" | "rm" | "ln" | "chmod" => Implement,
        "sed" | "perl" if has("-i") => Implement,
        "cat" | "head" | "tail" | "less" | "more" | "bat" | "rg" | "grep" | "egrep" | "fgrep" | "find" | "fd" | "ls" | "tree" | "wc" | "stat"
        | "file" | "du" | "pwd" | "which" | "sed" | "awk" | "nl" | "diff" | "jq" | "readlink" | "realpath" | "sort" | "uniq" | "cut"
        | "column" | "strings" | "xxd" | "basename" | "dirname" => Explore,
        "cargo" => match sub {
            "build" | "check" | "b" | "c" => Build,
            "test" | "t" | "clippy" | "fmt" | "nextest" => Test,
            _ => Other,
        },
        "go" => match sub {
            "build" => Build,
            "test" | "vet" => Test,
            _ => Other,
        },
        "npm" | "pnpm" | "yarn" | "bun" => {
            let target = if sub == "run" { args.iter().filter(|a| !a.starts_with('-')).nth(1).map(String::as_str).unwrap_or("") } else { sub };
            match target {
                "build" => Build,
                "test" | "lint" | "typecheck" => Test,
                _ => Other,
            }
        }
        "make" => match sub {
            "" | "build" | "all" => Build,
            "test" | "check" | "lint" => Test,
            _ => Other,
        },
        "tsc" | "rustc" | "gcc" | "cc" | "clang" | "cmake" | "ninja" => Build,
        "pytest" | "ruff" | "eslint" | "mypy" | "flake8" | "shellcheck" | "jest" | "vitest" | "tox" => Test,
        "python" | "python3" if has("-m") && matches!(args.iter().skip_while(|a| *a != "-m").nth(1).map(String::as_str), Some("pytest" | "unittest")) => Test,
        _ => Other,
    };
    Seg::Is(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Category::*;

    #[test]
    fn tool_names() {
        assert_eq!(classify("Read", None), Explore);
        assert_eq!(classify("Grep", None), Explore);
        assert_eq!(classify("Edit", None), Implement);
        assert_eq!(classify("apply_patch", None), Implement);
        assert_eq!(classify("Bash", None), Other, "a shell call with no command is unknown");
        assert_eq!(classify("WebFetch", None), Other);
    }

    #[test]
    fn commands() {
        let cases = [
            ("rg -n foo src", Explore),
            ("sed -n 1,40p src/main.rs", Explore),
            ("ls -la && cat README.md", Explore),
            ("cd src && grep -rn x .", Explore),
            ("apply_patch <<'EOF'\n*** Begin Patch\nEOF", Implement),
            ("sed -i 's/a/b/' f.rs", Implement),
            ("cat > notes.md <<'EOF'\nhello\nEOF", Implement),
            ("echo hi > out.txt", Implement),
            ("cargo build --release", Build),
            ("cargo test -q 2>&1 | tail -20", Test),
            ("cargo build && cargo test", Test),
            ("RUST_LOG=debug cargo clippy --all-targets", Test),
            ("npm run build", Build),
            ("npm test", Test),
            ("python3 -m pytest -q", Test),
            ("make", Build),
            ("git status --short", Git),
            ("git add -A && git commit -m 'x | y'", Git),
            ("bash -lc 'rg foo'", Explore),
            ("/bin/bash -lc \"cargo test\"", Test),
            ("timeout 30 pytest tests", Test),
            ("cargo test >/dev/null 2>&1", Test),
        ];
        for (cmd, want) in cases {
            assert_eq!(classify_command(cmd), want, "{cmd}");
        }
    }

    #[test]
    fn ambiguous_or_unknown_is_other() {
        for cmd in ["python3 tools/x.py", "rg foo && cargo build", "git diff && cargo test", "curl -s localhost", "", "echo done", "./run.sh", "bash -c"] {
            assert_eq!(classify_command(cmd), Other, "{cmd:?}");
        }
    }
}
