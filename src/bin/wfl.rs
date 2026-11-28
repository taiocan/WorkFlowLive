//! `wfl` — optional progress-reporting convention for agents without a native plan tool.
//!
//!   wfl progress --plan "Prepare data" "Rust export" "Tests"
//!   wfl progress --step "Rust export" --status active|done|pending|blocked
//!   wfl wo WO-B2 | INITIATIVE/WO-B2 | --none     (declare the work order from now on, WO-P11)
//!
//! This command only validates and acknowledges; it sends nothing and needs no network
//! (agent sandboxes often block it). The WorkFlow Live hook observes the command itself.

use workflowlive::event::TaskStatus;
use workflowlive::progress::{parse_args, parse_wo_args, USAGE, WO_USAGE};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("progress") => match parse_args(&args[1..]) {
            Ok(c) => {
                for d in &c.declare {
                    println!("wfl: planned  {d}");
                }
                for r in &c.reports {
                    let word = match r.status {
                        TaskStatus::InProgress => "active",
                        TaskStatus::Completed => "done",
                        TaskStatus::Blocked => "blocked",
                        _ => "pending",
                    };
                    println!("wfl: {word:<8} {}", r.label);
                }
            }
            Err(e) => {
                eprintln!("wfl: {e}\n{USAGE}");
                std::process::exit(2);
            }
        },
        Some("wo") => match parse_wo_args(&args[1..]) {
            Ok(Some(w)) => println!("wfl: now working on {w}"),
            Ok(None) => println!("wfl: now working on no work order"),
            Err(e) => {
                eprintln!("wfl: {e}\n{WO_USAGE}");
                std::process::exit(2);
            }
        },
        _ => {
            eprintln!("{USAGE}\n{WO_USAGE}");
            std::process::exit(2);
        }
    }
}
